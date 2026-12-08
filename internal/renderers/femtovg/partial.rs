// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Bookkeeping for repainting only the changed parts of the window.
//!
//! The window surface keeps its back buffers between frames. A back buffer of age `n` (as
//! EGL_EXT_buffer_age / GLX_EXT_buffer_age report it) holds the frame presented `n` frames ago,
//! so it misses the changes of the `n - 1` frames since, which [`DamageHistory`] remembers, and
//! of this frame. Everything else in it is up to date and is left alone.

use std::rc::Rc;

use i_slint_core::graphics::euclid;
use i_slint_core::lengths::{LogicalRect, ScaleFactor};
use i_slint_core::partial_renderer::{DirtyRegion, ScrollShift};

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

/// Whether the frames of a resize are drawn through the partial renderer.
///
/// A resized frame is repainted whole either way. Drawn through the partial renderer, it keeps
/// the cached geometry of the items current, and the children trackers skip the subtrees that
/// the resize leaves where they were: when only part of the tree moves (only the width
/// changes, and a column of fixed width stays put), that costs less than drawing without it,
/// and the frames after the resize have little left to compare. When most of the tree moves,
/// comparing every item is wasted work; such frames are drawn as without partial repainting,
/// and the first frame at the new size compares the items with the cache.
///
/// The frames tell which case it is: a tracked resize frame that visits more than half of the
/// items known to the cache turns tracking off, and the first frame after untracked resize
/// frames, which compares the items with what they were before the resize, turns it back on
/// when it visits at most half of them.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ResizeTracking {
    /// Resize frames go through the partial renderer.
    #[default]
    Track,
    /// Resize frames are drawn without the partial renderer.
    Skip,
    /// Like `Skip`, and resize frames were drawn so since the last frame through the partial
    /// renderer: the next one decides again.
    Skipped,
}

impl ResizeTracking {
    pub fn tracks(self) -> bool {
        self == Self::Track
    }

    /// After a resize frame drawn without the partial renderer.
    pub fn after_untracked_resize(self) -> Self {
        Self::Skipped
    }

    /// After a frame drawn through the partial renderer (a resize one when `tracked_resize`),
    /// whose dirty region computation visited `visited` items of the `known` ones the cache had.
    pub fn after_partial_frame(self, tracked_resize: bool, visited: usize, known: usize) -> Self {
        // The first frame visits everything there is to know.
        if known == 0 {
            return self;
        }
        let pays = visited * 2 <= known;
        match self {
            Self::Track if tracked_resize => {
                if pays {
                    Self::Track
                } else {
                    Self::Skip
                }
            }
            Self::Skipped => {
                if pays {
                    Self::Track
                } else {
                    Self::Skip
                }
            }
            other => other,
        }
    }
}

#[test]
fn resize_tracking() {
    use ResizeTracking::*;
    // The first frame, a resize from nothing, decides nothing.
    assert_eq!(Track.after_partial_frame(true, 3000, 0), Track);
    // A resize that moves part of the tree keeps being tracked, one that moves most of it not.
    assert_eq!(Track.after_partial_frame(true, 300, 3000), Track);
    assert_eq!(Track.after_partial_frame(true, 2900, 3000), Skip);
    // Frames at the same size don't change it.
    assert_eq!(Track.after_partial_frame(false, 2900, 3000), Track);
    assert_eq!(Skip.after_partial_frame(false, 10, 3000), Skip);
    // After untracked resize frames, the first frame at the new size decides.
    let skipped = Skip.after_untracked_resize().after_untracked_resize();
    assert_eq!(skipped, Skipped);
    assert_eq!(skipped.after_partial_frame(false, 2900, 3000), Skip);
    assert_eq!(skipped.after_partial_frame(false, 300, 3000), Track);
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

/// Whether frames are drawn through the frame store, from `SLINT_FEMTOVG_FRAME_STORE` (`0`
/// turns it off: the back buffer is repainted where it misses something, as before).
pub fn frame_store_enabled_from_env() -> bool {
    !matches!(
        std::env::var("SLINT_FEMTOVG_FRAME_STORE").as_deref(),
        Ok("0") | Ok("false") | Ok("off")
    )
}

/// Whether a texture of `width` × `height` fits in `max_size` pixels a side (the GPU's limit).
pub fn fits_texture(width: u32, height: u32, max_size: usize) -> bool {
    width as usize <= max_size && height as usize <= max_size
}

/// A texture that the frame store keeps.
pub trait StoreTexture {
    fn image_id(&self) -> femtovg::ImageId;
}

/// The frame as drawn, kept in a texture of the window's size between frames.
///
/// A back buffer of age `n` misses the changes of `n` frames; drawing them again costs as much
/// CPU as drawing them the first time. The store always holds the previous frame: each frame
/// draws only its change into it, and copies to the back buffer its change and what the buffer
/// misses, which costs the GPU a copy. And as the store holds the previous frame, a scroll can
/// move the pixels drawn already (see `PartialRenderer::enable_scroll_shift`), whatever the
/// age of the back buffer.
pub struct FrameStore<T> {
    /// The texture and its size.
    frame: Option<(Rc<T>, (u32, u32))>,
    /// A texture of the same size to move pixels through.
    scratch: Option<(Rc<T>, (u32, u32))>,
    /// Whether `frame` holds the last frame, drawn whole.
    valid: bool,
}

impl<T> Default for FrameStore<T> {
    fn default() -> Self {
        Self { frame: None, scratch: None, valid: false }
    }
}

impl<T: StoreTexture> FrameStore<T> {
    /// The texture to draw a frame of `width` × `height` into (made with `make` when there's
    /// none of that size), and whether it holds the previous frame. It doesn't hold a frame
    /// anymore until [`Self::frame_drawn`].
    pub fn target_for(
        &mut self,
        width: u32,
        height: u32,
        make: impl FnOnce(u32, u32) -> Option<Rc<T>>,
    ) -> Option<(Rc<T>, bool)> {
        if self.frame.as_ref().map(|(_, size)| *size) != Some((width, height)) {
            self.frame = None;
            self.scratch = None;
            self.valid = false;
            self.frame = make(width, height).map(|texture| (texture, (width, height)));
        }
        let frame = self.frame.as_ref()?.0.clone();
        Some((frame, std::mem::replace(&mut self.valid, false)))
    }

    /// The texture holds the frame just drawn.
    pub fn frame_drawn(&mut self) {
        self.valid = self.frame.is_some();
    }

    /// Frames aren't drawn through the store: frees its textures.
    pub fn invalidate(&mut self) {
        *self = Self::default();
    }

    /// Makes the scratch texture that [`Self::move_pixels`] moves pixels through (a texture
    /// can't be read and drawn into at once), of the size of the frame, with `make`.
    pub fn prepare_scratch(&mut self, make: impl FnOnce(u32, u32) -> Option<Rc<T>>) {
        let Some((_, size)) = self.frame else { return };
        if self.scratch.as_ref().map(|(_, size)| *size) != Some(size) {
            self.scratch = None;
            self.scratch = make(size.0, size.1).map(|texture| (texture, size));
        }
    }

    /// Moves the pixels of `shift` in `frame` (the store's texture). Returns `false` when it
    /// can't (no scratch texture): the frame has to be drawn whole then.
    #[must_use]
    pub fn move_pixels<R: femtovg::Renderer>(
        &self,
        canvas: &mut femtovg::Canvas<R>,
        frame: &T,
        shift: DeviceShift,
    ) -> bool {
        let (Some((scratch, scratch_size)), Some((stored, size))) = (&self.scratch, &self.frame)
        else {
            return false;
        };
        if scratch_size != size || stored.image_id() != frame.image_id() {
            return false;
        }
        let DeviceShift { rect, dx, dy } = shift;
        let source = DeviceRect {
            x: (rect.x as i64 - dx as i64) as u32,
            y: (rect.y as i64 - dy as i64) as u32,
            width: rect.width,
            height: rect.height,
        };
        // Drawing goes on into the frame afterwards.
        canvas.set_render_target(femtovg::RenderTarget::Image(scratch.image_id()));
        copy_image(canvas, frame.image_id(), &[source], (0, 0));
        canvas.set_render_target(femtovg::RenderTarget::Image(frame.image_id()));
        copy_image(canvas, scratch.image_id(), &[rect], (dx, dy));
        true
    }
}

/// A scroll's pixels to move, in device pixels: each pixel of `rect` takes the value of the
/// pixel `dx`, `dy` before it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DeviceShift {
    pub rect: DeviceRect,
    pub dx: i32,
    pub dy: i32,
}

/// The device pixels of `shift`. Its rectangle and distance are on device pixel boundaries.
#[allow(clippy::unnecessary_cast)] // `Coord` is an integer with `slint_int_coord`
pub fn device_shift(shift: ScrollShift, scale_factor: ScaleFactor) -> DeviceShift {
    let scale = scale_factor.get();
    let device = |v: f32| (v * scale).round();
    let b = shift.rect.to_box2d();
    let (x0, y0) = (device(b.min.x as f32).max(0.), device(b.min.y as f32).max(0.));
    let (x1, y1) = (device(b.max.x as f32).max(x0), device(b.max.y as f32).max(y0));
    DeviceShift {
        rect: DeviceRect {
            x: x0 as u32,
            y: y0 as u32,
            width: (x1 - x0) as u32,
            height: (y1 - y0) as u32,
        },
        dx: device(shift.delta.x as f32) as i32,
        dy: device(shift.delta.y as f32) as i32,
    }
}

/// Sets the pixels of `rect` of the current render target to `color`, exactly.
pub fn fill_exactly<R: femtovg::Renderer>(
    canvas: &mut femtovg::Canvas<R>,
    rect: DeviceRect,
    color: femtovg::Color,
) {
    canvas.save();
    canvas.reset();
    canvas.global_composite_operation(femtovg::CompositeOperation::Copy);
    let mut paint = femtovg::Paint::color(color);
    paint.set_anti_alias(false);
    let mut path = femtovg::Path::new();
    path.rect(rect.x as f32, rect.y as f32, rect.width as f32, rect.height as f32);
    canvas.fill_path(&path, &paint);
    canvas.restore();
}

/// Copies the pixels of `rects` of the image `source` to the current render target, at the same
/// place moved by `offset`: exactly, replacing what's there.
pub fn copy_image<R: femtovg::Renderer>(
    canvas: &mut femtovg::Canvas<R>,
    source: femtovg::ImageId,
    rects: &[DeviceRect],
    offset: (i32, i32),
) {
    let Ok((width, height)) = canvas.image_size(source) else { return };
    canvas.save();
    canvas.reset();
    canvas.global_composite_operation(femtovg::CompositeOperation::Copy);
    let mut paint = femtovg::Paint::image(
        source,
        offset.0 as f32,
        offset.1 as f32,
        width as f32,
        height as f32,
        0.,
        1.,
    );
    paint.set_anti_alias(false);
    for rect in rects {
        let mut path = femtovg::Path::new();
        path.rect(rect.x as f32, rect.y as f32, rect.width as f32, rect.height as f32);
        canvas.fill_path(&path, &paint);
    }
    canvas.restore();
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

    struct FakeTexture(usize);
    impl StoreTexture for FakeTexture {
        fn image_id(&self) -> femtovg::ImageId {
            unreachable!()
        }
    }

    #[test]
    fn frame_store_without_a_texture() {
        // A window larger than the GPU's textures: no store, the frame is drawn into the window.
        assert!(fits_texture(16384, 600, 16384));
        assert!(!fits_texture(16385, 600, 16384));
        assert!(!fits_texture(600, 20000, 16384));
        let mut store = FrameStore::<FakeTexture>::default();
        assert!(store.target_for(20000, 600, |_, _| None).is_none());
        store.frame_drawn();
        // It's tried again, and a store made later doesn't hold a frame yet.
        let (texture, valid) =
            store.target_for(20000, 600, |_, _| Some(Rc::new(FakeTexture(1)))).unwrap();
        assert_eq!((texture.0, valid), (1, false));
        store.frame_drawn();
        assert!(store.target_for(20000, 600, |_, _| unreachable!()).unwrap().1);
        // The scratch texture is made once for a size.
        store.prepare_scratch(|_, _| Some(Rc::new(FakeTexture(2))));
        store.prepare_scratch(|_, _| unreachable!());
    }
}
