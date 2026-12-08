// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

//! Module for a renderer proxy that tries to render only the parts of the tree that have changed.
//!
//! This is the way the partial renderer work:
//!
//! 1. [`PartialRenderer::compute_dirty_regions`] will go over the items and try to compute the region that needs to be repainted.
//!    If either the bounding box has changed, or the PropertyTracker that tracks the rendering properties is dirty, then the
//!    region is marked dirty.
//!    That pass also register dependencies on every geometry, and on the non-dirty property trackers.
//!    Tetogram: the children of each item are visited within a tracker of their own (see
//!    `PartialRenderingCachedData::children_tracker`), so the dependencies of a subtree mark
//!    the trackers of all its ancestors dirty. A subtree whose tracker is clean, and which is
//!    where it was, is skipped: a frame visits only the paths to what changed.
//! 2. The Renderer calls [`PartialRenderer::filter_item`] For most items. Tetogram: before that,
//!    [`ItemRenderer::skip_item_and_children`] skips the items whose subtree covers nothing of
//!    the dirty region.
//!    This assume that the cached geometry was requested in the previous step. So it will not register new dependencies.
//! 3. Then the renderer calls the rendering function for each item that needs to be rendered.
//!    This register dependencies only on the rendering tracker.
//!

use crate::Coord;
use crate::item_rendering::{
    ItemRenderer, ItemRendererFeatures, RenderBorderRectangle, RenderImage, RenderRectangle,
    RenderText,
};
use crate::item_tree::{
    ItemTreeRc, ItemTreeWeak, ItemVisitor, ItemVisitorVTable, ParentItemTraversalMode,
    VisitChildrenResult,
};
#[cfg(feature = "path")]
use crate::items::Path;
use crate::items::{
    BackdropBlur, BoxShadow, Clip, Empty, Flickable, ItemRc, ItemRef, Layer, Opacity,
    RenderingResult, TextInput,
};
use crate::lengths::{
    ItemTransform, LogicalBorderRadius, LogicalPoint, LogicalPx, LogicalRect, LogicalSize,
    LogicalVector, ScaleFactor,
};
use crate::properties::PropertyTracker;
use crate::window::WindowAdapter;
use alloc::boxed::Box;
use alloc::rc::Rc;
use core::cell::{Cell, RefCell};
use core::pin::Pin;
use vtable::VRc;

/// This structure must be present in items that are Rendered and contains information.
/// Used by the backend.
#[derive(Default, Debug)]
#[repr(C)]
pub struct CachedRenderingData {
    /// Used and modified by the backend, should be initialized to 0 by the user code
    pub(crate) cache_index: Cell<usize>,
    /// Used and modified by the backend, should be initialized to 0 by the user code.
    /// The backend compares this generation against the one of the cache to verify
    /// the validity of the cache_index field.
    pub(crate) cache_generation: Cell<usize>,
}

impl CachedRenderingData {
    /// This function can be used to remove an entry from the rendering cache for a given item, if it
    /// exists, i.e. if any data was ever cached. This is typically called by the graphics backend's
    /// implementation of the release_item_graphics_cache function.
    fn release(&self, cache: &mut PartialRendererCache) -> Option<PartialRenderingCachedData> {
        if self.cache_generation.get() == cache.generation() {
            let index = self.cache_index.get();
            self.cache_generation.set(0);
            Some(cache.remove(index))
        } else {
            None
        }
    }

    /// Return the value if it is in the cache
    fn get_entry<'a>(
        &self,
        cache: &'a mut PartialRendererCache,
    ) -> Option<&'a mut PartialRenderingCachedData> {
        let index = self.cache_index.get();
        if self.cache_generation.get() == cache.generation() { cache.get_mut(index) } else { None }
    }
}

/// After rendering an item, we cache the geometry and the transform it applies to
/// children.
///
/// `sibling_index` (the item's rank among all its z-ordered siblings when it was last
/// visited; compared in `compute_dirty_regions` against the rank counted over the items
/// that already had a cache entry, so appearing siblings don't shift it) is a `u16` stored
/// in each variant, so it fits the enum's padding without growing the cache entry on 32- or
/// 64-bit. It is excluded from geometry comparisons.
#[derive(Clone)]
pub enum CachedItemBoundingBoxAndTransform {
    /// A regular item with a translation
    RegularItem {
        /// The item's bounding rect relative to its parent.
        bounding_rect: LogicalRect,
        /// The item's offset relative to its parent.
        offset: LogicalVector,
        sibling_index: u16,
    },
    /// An item such as Rotate that defines an additional transformation
    ItemWithTransform {
        /// The item's bounding rect relative to its parent.
        bounding_rect: LogicalRect,
        /// The item's transform to apply to children.
        transform: Box<ItemTransform>,
        sibling_index: u16,
    },
    /// A clip item.
    ClipItem {
        /// The item's geometry relative to its parent.
        geometry: LogicalRect,
        sibling_index: u16,
    },
}

impl CachedItemBoundingBoxAndTransform {
    fn bounding_rect(&self) -> &LogicalRect {
        match self {
            CachedItemBoundingBoxAndTransform::RegularItem { bounding_rect, .. } => bounding_rect,
            CachedItemBoundingBoxAndTransform::ItemWithTransform { bounding_rect, .. } => {
                bounding_rect
            }
            CachedItemBoundingBoxAndTransform::ClipItem { geometry, .. } => geometry,
        }
    }

    fn transform(&self) -> ItemTransform {
        match self {
            CachedItemBoundingBoxAndTransform::RegularItem { offset, .. } => {
                ItemTransform::translation(offset.x as f32, offset.y as f32)
            }
            CachedItemBoundingBoxAndTransform::ItemWithTransform { transform, .. } => **transform,
            CachedItemBoundingBoxAndTransform::ClipItem { geometry, .. } => {
                ItemTransform::translation(geometry.origin.x as f32, geometry.origin.y as f32)
            }
        }
    }

    fn sibling_index(&mut self) -> &mut u16 {
        match self {
            CachedItemBoundingBoxAndTransform::RegularItem { sibling_index, .. }
            | CachedItemBoundingBoxAndTransform::ItemWithTransform { sibling_index, .. }
            | CachedItemBoundingBoxAndTransform::ClipItem { sibling_index, .. } => sibling_index,
        }
    }

    /// Compare the geometry (bounding rect, transform, clip), ignoring `sibling_index`.
    fn same_geometry(&self, other: &Self) -> bool {
        use CachedItemBoundingBoxAndTransform::*;
        match (self, other) {
            (
                RegularItem { bounding_rect: a, offset: oa, .. },
                RegularItem { bounding_rect: b, offset: ob, .. },
            ) => a == b && oa == ob,
            (
                ItemWithTransform { bounding_rect: a, transform: ta, .. },
                ItemWithTransform { bounding_rect: b, transform: tb, .. },
            ) => a == b && ta == tb,
            (ClipItem { geometry: a, .. }, ClipItem { geometry: b, .. }) => a == b,
            _ => false,
        }
    }

    fn new<T: ItemRendererFeatures>(
        item_rc: &ItemRc,
        window_adapter: &Rc<dyn WindowAdapter>,
        sibling_index: u16,
    ) -> Self {
        let geometry = item_rc.geometry();

        if item_rc.borrow().as_ref().clips_children() {
            return Self::ClipItem { geometry, sibling_index };
        }

        // Evaluate the bounding rect untracked, as properties that affect the bounding rect are already tracked
        // at rendering time.
        let bounding_rect = crate::properties::evaluate_no_tracking(|| {
            item_rc.bounding_rect(&geometry, window_adapter)
        });

        if let Some(complex_child_transform) = (T::SUPPORTS_TRANSFORMATIONS
            && window_adapter.renderer().supports_transformations())
        .then(|| item_rc.children_transform())
        .flatten()
        {
            Self::ItemWithTransform {
                bounding_rect,
                transform: complex_child_transform
                    .then_translate(geometry.origin.to_vector().cast())
                    .into(),
                sibling_index,
            }
        } else {
            Self::RegularItem { bounding_rect, offset: geometry.origin.to_vector(), sibling_index }
        }
    }
}

struct PartialRenderingCachedData {
    /// The geometry of the item as it was previously rendered.
    pub data: CachedItemBoundingBoxAndTransform,
    /// The property tracker that should be used to evaluate whether the item needs to be re-rendered
    pub tracker: Option<core::pin::Pin<Box<PropertyTracker>>>,
    /// The clipped region the item covers on screen, as of its last visit by
    /// [`PartialRenderer::compute_dirty_regions`]. When the item's tree is destroyed, the union
    /// of its items' regions is repainted (see [`PartialRenderingState::free_graphics_resources`]).
    screen_rect: LogicalRect,
    /// Tetogram: tracks what the visit of the item's children depends on: their geometries,
    /// their rendering trackers, the models of the repeaters among them, and the children
    /// trackers of their own children. Clean, nothing in the children changed since their last
    /// visit, which [`PartialRenderer::compute_dirty_regions`] skips then. It can be set dirty
    /// (see [`PartialRendererCache::new_trackers`]), which marks the ancestors dirty too.
    children_tracker: Option<Pin<Box<PropertyTracker<true>>>>,
    /// The transform to the screen and the clip that the children were last visited with,
    /// `None` when they were not visited.
    children_state: Option<(ItemTransform, LogicalRect)>,
    /// What the children covered at their last visit.
    children: SubtreeSummary,
    /// Tetogram: for a `TextInput`, the tracker of its caret and selection and where they were
    /// drawn, in the item's coordinates (see `TextInput::caret_and_selection_rect`).
    caret: Option<(Pin<Box<PropertyTracker>>, LogicalRect)>,
    /// Tetogram: for a `Flickable`, its content offset at its last visit, to tell how far its
    /// content scrolled since (see [`PartialRenderer::enable_scroll_shift`]).
    content_offset: Option<LogicalVector>,
}
impl PartialRenderingCachedData {
    fn new(data: CachedItemBoundingBoxAndTransform) -> Self {
        Self {
            data,
            tracker: None,
            screen_rect: LogicalRect::default(),
            children_tracker: None,
            children_state: None,
            children: SubtreeSummary::default(),
            caret: None,
            content_offset: None,
        }
    }

    /// The trackers of what the item draws.
    fn rendering_trackers(&self) -> impl Iterator<Item = Pin<&PropertyTracker>> {
        self.tracker.iter().chain(self.caret.iter().map(|(tracker, _)| tracker)).map(|t| t.as_ref())
    }

    /// The region that the item and its children cover on screen.
    fn subtree_screen_rect(&self) -> LogicalRect {
        union_of_non_empty(self.screen_rect, self.children.screen_rect)
    }
}

/// What a subtree of items covers, see [`PartialRenderer::compute_dirty_regions`].
#[derive(Clone, Copy, Default, Debug)]
struct SubtreeSummary {
    /// The union of the clipped screen rects of the items.
    screen_rect: LogicalRect,
    /// Whether a `BackdropBlur` is among the items: blurs are collected every frame, so such a
    /// subtree is always visited.
    backdrop_blur: bool,
}

impl SubtreeSummary {
    fn add(&mut self, other: &SubtreeSummary) {
        self.screen_rect = union_of_non_empty(self.screen_rect, other.screen_rect);
        self.backdrop_blur |= other.backdrop_blur;
    }
}

/// The union of two rects, ignoring an empty one (where `LogicalRect::union` would stretch the
/// result towards the empty rect's origin).
fn union_of_non_empty(a: LogicalRect, b: LogicalRect) -> LogicalRect {
    if a.is_empty() {
        b
    } else if b.is_empty() {
        a
    } else {
        a.union(&b)
    }
}

/// The state that [`PartialRenderer::compute_dirty_regions`] passes from an item to its children.
#[derive(Clone, Copy)]
struct ComputeDirtyRegionState {
    transform_to_screen: ItemTransform,
    old_transform_to_screen: ItemTransform,
    clipped: LogicalRect,
    must_refresh_children: bool,
    /// Tetogram: the items are drawn straight into the window, as opaque as they are: no
    /// ancestor is a translucent opacity layer, a cached layer, a rounded clip or a
    /// transformation. Only there can a uniform background be told and pixels be moved.
    plain: bool,
    /// Tetogram: the items are in a scrolled `Flickable` whose pixels are moved: their old
    /// transform to the screen is where their pixels are after the move, see
    /// [`PartialRenderer::enable_scroll_shift`].
    shifted: bool,
}

impl ComputeDirtyRegionState {
    /// Adjust transform_to_screen and old_transform_to_screen to map from item coordinates
    /// to the screen when using it on a child, specified by its children transform.
    fn adjust_transforms_for_child(
        &mut self,
        children_transform: &ItemTransform,
        old_children_transform: &ItemTransform,
    ) {
        self.transform_to_screen = children_transform.then(&self.transform_to_screen);
        self.old_transform_to_screen = old_children_transform.then(&self.old_transform_to_screen);
    }
}

/// The ranks of an item's children among their z-ordered siblings, see
/// [`PartialRenderer::compute_dirty_regions`].
#[derive(Default)]
struct SiblingCounters {
    /// Counts every visited item; what gets stored in the cache entry.
    all: u16,
    /// Counts only the items that already have a cache entry; what the stored rank is
    /// compared against.
    known: u16,
}

/// What [`PartialRenderer::compute_dirty_regions`] does with the children of an item.
enum Children {
    /// Visit them with this state.
    Visit(ComputeDirtyRegionState),
    /// Nothing in them changed: skip them, they cover what they covered.
    Reuse(SubtreeSummary),
    /// Skip them, they are clipped away.
    Skip,
}

/// The cache that needs to be held by the Window for the partial rendering
struct PartialRendererCache {
    slab: slab::Slab<PartialRenderingCachedData>,
    generation: usize,
    /// Tetogram: the items that got a rendering tracker while being drawn. The tracker isn't
    /// registered to the children tracker of the item's parent yet (that happens when the parent
    /// visits its children), so the next [`PartialRenderer::compute_dirty_regions`] first sets
    /// the parent's children tracker dirty to visit them.
    new_trackers: alloc::vec::Vec<crate::item_tree::ItemWeak>,
}

impl Default for PartialRendererCache {
    fn default() -> Self {
        Self { slab: Default::default(), generation: 1, new_trackers: Default::default() }
    }
}

impl PartialRendererCache {
    /// Returns the generation of the cache. The generation starts at 1 and is increased
    /// whenever the cache is cleared, for example when the GL context is lost.
    pub fn generation(&self) -> usize {
        self.generation
    }

    /// Retrieves a mutable reference to the cached graphics data at index.
    pub fn get_mut(&mut self, index: usize) -> Option<&mut PartialRenderingCachedData> {
        self.slab.get_mut(index)
    }

    /// Inserts data into the cache and returns the index for retrieval later.
    pub fn insert(&mut self, data: PartialRenderingCachedData) -> usize {
        self.slab.insert(data)
    }

    /// Removes the cached graphics data at the given index.
    pub fn remove(&mut self, index: usize) -> PartialRenderingCachedData {
        self.slab.remove(index)
    }

    /// Removes all entries from the cache and increases the cache's generation count, so
    /// that stale index access can be avoided.
    pub fn clear(&mut self) {
        self.slab.clear();
        self.generation += 1;
        self.new_trackers.clear();
    }
}

/// A region composed of a few rectangles that need to be redrawn.
#[derive(Default, Clone)]
pub struct DirtyRegion {
    rectangles: [euclid::Box2D<Coord, LogicalPx>; Self::MAX_COUNT],
    count: usize,
}

impl core::fmt::Debug for DirtyRegion {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?}", &self.rectangles[..self.count])
    }
}

impl DirtyRegion {
    /// The maximum number of rectangles that can be stored in a DirtyRegion
    pub const MAX_COUNT: usize = 3;

    /// An iterator over the part of the region (they can overlap)
    pub fn iter(&self) -> impl Iterator<Item = euclid::Box2D<Coord, LogicalPx>> + '_ {
        (0..self.count).map(|x| self.rectangles[x])
    }

    /// Add a rectangle to the region.
    ///
    /// Note that if the region becomes too complex, it might be simplified by being bigger than the actual union.
    pub fn add_rect(&mut self, rect: LogicalRect) {
        self.add_box(rect.to_box2d());
    }

    /// Add a box to the region
    ///
    /// Note that if the region becomes too complex, it might be simplified by being bigger than the actual union.
    pub fn add_box(&mut self, b: euclid::Box2D<Coord, LogicalPx>) {
        if b.is_empty() {
            return;
        }
        let mut i = 0;
        while i < self.count {
            let r = &self.rectangles[i];
            if r.contains_box(&b) {
                // the rectangle is already in the union
                return;
            } else if b.contains_box(r) {
                self.rectangles.swap(i, self.count - 1);
                self.count -= 1;
                continue;
            }
            i += 1;
        }

        if self.count < Self::MAX_COUNT {
            self.rectangles[self.count] = b;
            self.count += 1;
        } else {
            let best_merge = (0..self.count)
                .map(|i| (i, self.rectangles[i].union(&b).area() - self.rectangles[i].area()))
                .min_by(|a, b| PartialOrd::partial_cmp(&a.1, &b.1).unwrap())
                .expect("There should always be rectangles")
                .0;
            self.rectangles[best_merge] = self.rectangles[best_merge].union(&b);
        }
    }

    /// Make an union of two regions.
    ///
    /// Note that if the region becomes too complex, it might be simplified by being bigger than the actual union
    #[must_use]
    pub fn union(&self, other: &Self) -> Self {
        let mut s = self.clone();
        for o in other.iter() {
            s.add_box(o)
        }
        s
    }

    /// Bounding rectangle of the region.
    #[must_use]
    pub fn bounding_rect(&self) -> LogicalRect {
        self.iter().reduce(|a, b| a.union(&b)).map(|r| r.to_rect()).unwrap_or_default()
    }

    /// Intersection of a region and a rectangle.
    #[must_use]
    pub fn intersection(&self, other: LogicalRect) -> DirtyRegion {
        let mut ret = self.clone();
        let other = other.to_box2d();
        let mut i = 0;
        while i < ret.count {
            if let Some(x) = ret.rectangles[i].intersection(&other) {
                ret.rectangles[i] = x;
            } else {
                ret.count -= 1;
                ret.rectangles.swap(i, ret.count);
                continue;
            }
            i += 1;
        }
        ret
    }

    fn draw_intersects(&self, clipped_geom: LogicalRect) -> bool {
        let b = clipped_geom.to_box2d();
        self.iter().any(|r| r.intersects(&b))
    }

    /// Tetogram: the region moved by `delta`.
    #[must_use]
    fn translate(&self, delta: LogicalVector) -> DirtyRegion {
        let mut ret = self.clone();
        for r in &mut ret.rectangles[..ret.count] {
            *r = r.translate(delta);
        }
        ret
    }
}

/// Tetogram: a scroll that the renderer applies by moving the pixels already drawn, see
/// [`PartialRenderer::enable_scroll_shift`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollShift {
    /// Where the moved pixels go, in window coordinates, on device pixel boundaries: each pixel
    /// `p` in it takes the value that the pixel at `p - delta` had in the previous frame.
    pub rect: LogicalRect,
    /// How far the pixels move: a whole number of device pixels, along one axis.
    pub delta: LogicalVector,
}

/// Tetogram: the state of [`PartialRenderer::enable_scroll_shift`] during a frame.
#[derive(Default)]
struct ShiftState {
    /// The device pixels per logical pixel, when the renderer can move pixels.
    scale: Option<f32>,
    /// What was drawn so far in the frame (in z-order, as far as the visit tells), until a scroll
    /// is found: the clipped screen rect, and whether it's an opaque rectangle of one colour.
    painted: alloc::vec::Vec<(LogicalRect, bool)>,
    /// The scroll found in the frame.
    scroll: Option<ScrollCandidate>,
    /// The scroll that the renderer applies, see [`PartialRenderer::scroll_shift`].
    result: Option<ScrollShift>,
}

/// Tetogram: whether scrolls may move pixels, from `SLINT_SCROLL_SHIFT` (`0` turns it off).
fn scroll_shift_enabled_from_env() -> bool {
    #[cfg(feature = "std")]
    {
        !matches!(std::env::var("SLINT_SCROLL_SHIFT").as_deref(), Ok("0") | Ok("false") | Ok("off"))
    }
    #[cfg(not(feature = "std"))]
    {
        true
    }
}

/// Tetogram: a `Flickable` whose content moved by a whole number of device pixels over a
/// background of one colour, see [`PartialRenderer::enable_scroll_shift`].
struct ScrollCandidate {
    /// The visible area of the content, the clip of the Flickable on screen.
    clip: LogicalRect,
    /// The device pixels that the clip touches (see [`device_aligned`]): the moved ones.
    outer: LogicalRect,
    /// How far the content moved on screen.
    delta: LogicalVector,
    /// What changed before the Flickable in z-order (behind it), at the position of the previous
    /// frame.
    before: DirtyRegion,
    /// What changed in the content, at the position of this frame (relative to the moved pixels).
    inside: DirtyRegion,
    /// What's drawn over the content (after the Flickable in z-order), within the device pixels
    /// that the clip touches.
    front: DirtyRegion,
    /// The visit of the content is over: what's visited now is drawn over it.
    after_started: bool,
}

impl ScrollCandidate {
    /// The device-aligned rectangles of the clip: the pixels it touches, and the pixels it
    /// covers whole.
    fn outer_and_inner(&self, scale: f32) -> (LogicalRect, LogicalRect) {
        device_aligned(self.clip, scale)
    }
}

/// The smallest rectangle on device pixel boundaries that holds `rect`, and the largest one
/// within it.
fn device_aligned(rect: LogicalRect, scale: f32) -> (LogicalRect, LogicalRect) {
    let to_rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
        LogicalRect::new(
            LogicalPoint::new((x0 / scale) as Coord, (y0 / scale) as Coord),
            LogicalSize::new(
                ((x1 - x0).max(0.) / scale) as Coord,
                ((y1 - y0).max(0.) / scale) as Coord,
            ),
        )
    };
    let b = rect.to_box2d();
    // Coordinates within a thousandth of a pixel of a boundary are on it.
    let (x0, y0) = (b.min.x as f32 * scale, b.min.y as f32 * scale);
    let (x1, y1) = (b.max.x as f32 * scale, b.max.y as f32 * scale);
    let floor = |v: f32| (v + 1e-3).floor();
    let ceil = |v: f32| (v - 1e-3).ceil();
    (
        to_rect(floor(x0), floor(y0), ceil(x1), ceil(y1)),
        to_rect(ceil(x0), ceil(y0), floor(x1), floor(y1)),
    )
}

/// Tetogram: what a rectangle item paints, see [`rectangle_paint`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RectanglePaint {
    /// Nothing: a transparent background without a border.
    Nothing,
    /// An opaque rectangle of one colour, without rounded corners or a border, over all of its
    /// geometry.
    UniformCover,
    /// Something else, or it's not a rectangle item.
    Other,
}

/// Tetogram: what `item` paints, when it's a rectangle (or a window).
fn rectangle_paint(item: Pin<ItemRef>) -> RectanglePaint {
    use crate::Brush;
    use crate::items::{BasicBorderRectangle, BorderRectangle, Rectangle, WindowItem};
    let no_border = |width: crate::lengths::LogicalLength, color: Brush| {
        width.get() <= 0 as Coord || color.is_transparent()
    };
    let paint = |background: Brush, border: bool, square: bool| {
        if background.is_transparent() && !border {
            RectanglePaint::Nothing
        } else if !border
            && square
            && matches!(background, Brush::SolidColor(color) if color.alpha() == 255)
        {
            RectanglePaint::UniformCover
        } else {
            RectanglePaint::Other
        }
    };
    crate::properties::evaluate_no_tracking(|| {
        if let Some(r) = ItemRef::downcast_pin::<Rectangle>(item) {
            paint(r.background(), false, true)
        } else if let Some(r) = ItemRef::downcast_pin::<BasicBorderRectangle>(item) {
            paint(
                r.background(),
                !no_border(r.border_width(), r.border_color()),
                r.border_radius().get() <= 0 as Coord,
            )
        } else if let Some(r) = ItemRef::downcast_pin::<BorderRectangle>(item) {
            let square = [
                r.border_radius(),
                r.border_top_left_radius(),
                r.border_top_right_radius(),
                r.border_bottom_left_radius(),
                r.border_bottom_right_radius(),
            ]
            .iter()
            .all(|radius| radius.get() <= 0 as Coord);
            paint(r.background(), !no_border(r.border_width(), r.border_color()), square)
        } else if let Some(w) = ItemRef::downcast_pin::<WindowItem>(item) {
            paint(w.background(), false, true)
        } else {
            RectanglePaint::Other
        }
    })
}

/// Tetogram: whether the children of `item` aren't drawn straight into the window, as opaque as
/// they are (see `ComputeDirtyRegionState::plain`).
fn breaks_plain(item: Pin<ItemRef>, geometry: &CachedItemBoundingBoxAndTransform) -> bool {
    if matches!(geometry, CachedItemBoundingBoxAndTransform::ItemWithTransform { .. })
        || ItemRef::downcast_pin::<Layer>(item).is_some()
    {
        return true;
    }
    crate::properties::evaluate_no_tracking(|| {
        if let Some(opacity) = ItemRef::downcast_pin::<Opacity>(item) {
            opacity.opacity() < 1.
        } else if let Some(clip) = ItemRef::downcast_pin::<Clip>(item) {
            clip.clip()
                && [
                    clip.border_top_left_radius(),
                    clip.border_top_right_radius(),
                    clip.border_bottom_left_radius(),
                    clip.border_bottom_right_radius(),
                    clip.border_width(),
                ]
                .iter()
                .any(|l| l.get() > 0 as Coord)
        } else {
            false
        }
    })
}

/// Tetogram: whether a renderer may draw the children of `item` itself, as a layer, so that they
/// aren't drawn (or known as drawn) through the partial renderer one by one.
fn draws_children_as_layer(item: Pin<ItemRef>) -> bool {
    ItemRef::downcast_pin::<Layer>(item).is_some()
        || ItemRef::downcast_pin::<Opacity>(item).is_some_and(|opacity| {
            crate::properties::evaluate_no_tracking(|| opacity.opacity() < 1.)
        })
}

/// Tetogram: the content offset of a Flickable.
fn content_offset(flickable: Pin<&Flickable>) -> LogicalVector {
    crate::properties::evaluate_no_tracking(|| {
        LogicalVector::from_lengths(flickable.content_x(), flickable.content_y())
    })
}

/// Whether a transform only translates.
fn is_translation(t: &ItemTransform) -> bool {
    (t.m11, t.m12, t.m21, t.m22) == (1., 0., 0., 1.)
}

/// Tetogram: whether an item whose geometry changed from `old` to `new` is where it was on the
/// screen, its old transform to the screen being `old_transform` and its new one
/// `new_transform` (they differ inside a scrolled Flickable whose pixels are moved).
fn same_on_screen(
    old: &CachedItemBoundingBoxAndTransform,
    new: &CachedItemBoundingBoxAndTransform,
    old_transform: &ItemTransform,
    new_transform: &ItemTransform,
) -> bool {
    use CachedItemBoundingBoxAndTransform::{ClipItem, RegularItem};
    let (old_rect, old_offset, new_rect, new_offset) = match (old, new) {
        (
            RegularItem { bounding_rect: old_rect, offset: old_offset, .. },
            RegularItem { bounding_rect: new_rect, offset: new_offset, .. },
        ) => (old_rect, *old_offset, new_rect, *new_offset),
        (ClipItem { geometry: old_rect, .. }, ClipItem { geometry: new_rect, .. }) => {
            (old_rect, old_rect.origin.to_vector(), new_rect, new_rect.origin.to_vector())
        }
        _ => return false,
    };
    if !is_translation(old_transform) || !is_translation(new_transform) {
        return false;
    }
    let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
    let old_shift = euclid::vec2::<f32, LogicalPx>(old_transform.m31, old_transform.m32);
    let new_shift = euclid::vec2::<f32, LogicalPx>(new_transform.m31, new_transform.m32);
    let old_origin = old_offset.cast::<f32>() + old_shift;
    let new_origin = new_offset.cast::<f32>() + new_shift;
    old_rect.size == new_rect.size
        && old_rect.origin - old_offset.to_point() == new_rect.origin - new_offset.to_point()
        && near(old_origin.x, new_origin.x)
        && near(old_origin.y, new_origin.y)
}

impl From<LogicalRect> for DirtyRegion {
    fn from(value: LogicalRect) -> Self {
        let mut s = Self::default();
        s.add_rect(value);
        s
    }
}

/// This enum describes which parts of the buffer passed to the `SoftwareRenderer` may be re-used to speed up painting.
// FIXME: #[non_exhaustive] #3023
#[derive(PartialEq, Eq, Debug, Clone, Default, Copy)]
pub enum RepaintBufferType {
    #[default]
    /// The full window is always redrawn. No attempt at partial rendering will be made.
    NewBuffer,
    /// Only redraw the parts that have changed since the previous call to render().
    ///
    /// This variant assumes that the same buffer is passed on every call to render() and
    /// that it still contains the previously rendered frame.
    ReusedBuffer,

    /// Redraw the part that have changed since the last two frames were drawn.
    ///
    /// This is used when using double buffering and swapping of the buffers.
    SwappedBuffers,
}

/// Map `rect` (relative to its parent) to screen space through `transform` and clip it
/// to `clip_rect`. Returns `None` when nothing of the rectangle is visible.
fn clipped_screen_rect(
    rect: &LogicalRect,
    transform: &ItemTransform,
    clip_rect: &LogicalRect,
) -> Option<LogicalRect> {
    screen_rect(rect, transform)?.intersection(clip_rect)
}

/// Map `rect` (relative to its parent) to screen space through `transform`.
fn screen_rect(rect: &LogicalRect, transform: &ItemTransform) -> Option<LogicalRect> {
    #[cfg(not(slint_int_coord))]
    if !rect.origin.is_finite() {
        // Account for NaN
        return None;
    }

    if rect.is_empty() {
        return None;
    }
    let rect = rect.cast();
    // Fast path for the common case of a pure translation, so that the per-item,
    // per-frame calls of `compute_dirty_regions` skip the four-corner transform.
    let transformed =
        if (transform.m11, transform.m12, transform.m21, transform.m22) == (1., 0., 0., 1.) {
            rect.translate(euclid::vec2(transform.m31, transform.m32))
        } else {
            transform.outer_transformed_rect(&rect)
        };
    Some(transformed.cast())
}

/// Put this structure in the renderer to help with partial rendering
///
/// This is constructed from a [`PartialRenderingState`]
pub struct PartialRenderer<'a, T> {
    cache: &'a RefCell<PartialRendererCache>,
    /// The region of the screen which is considered dirty and that should be repainted
    pub dirty_region: DirtyRegion,
    /// The actual renderer which the drawing call will be forwarded to
    pub actual_renderer: T,
    /// The window adapter the renderer is rendering into.
    pub window_adapter: Rc<dyn WindowAdapter>,
    /// What each `BackdropBlur` item reads, including the parts outside of its clip,
    /// see [`Self::expand_to_backdrop_blurs`].
    backdrop_blurs: alloc::vec::Vec<LogicalRect>,
    /// Tetogram: how many items [`Self::compute_dirty_regions`] visited in this frame.
    visited_items: usize,
    /// Tetogram: see [`Self::enable_scroll_shift`].
    shift: ShiftState,
}

impl<'a, T: ItemRenderer + ItemRendererFeatures> PartialRenderer<'a, T> {
    /// Create a new PartialRenderer
    fn new(
        cache: &'a RefCell<PartialRendererCache>,
        initial_dirty_region: DirtyRegion,
        actual_renderer: T,
    ) -> Self {
        let window_adapter = actual_renderer.window().window_adapter();
        Self {
            cache,
            dirty_region: initial_dirty_region,
            actual_renderer,
            window_adapter,
            backdrop_blurs: Default::default(),
            visited_items: 0,
            shift: Default::default(),
        }
    }

    /// Tetogram: lets the frame scroll a `Flickable` by moving the pixels already drawn, at
    /// `scale_factor` device pixels per logical pixel. Call it before
    /// [`PartialRenderingState::apply_dirty_region`], only when the buffer holds the previous
    /// frame as a whole (a buffer age of 1, and no other region to repaint for it), and apply
    /// [`Self::scroll_shift`] to the buffer before drawing.
    ///
    /// When only the content offset of a Flickable changed by a whole number of device pixels
    /// along one axis, and what's drawn behind its visible area is one opaque rectangle of one
    /// colour (a wallpaper image or a gradient doesn't move with the content, so it can't be
    /// moved), the dirty region holds instead of the visible area only the strip that the move
    /// uncovers, what changed in the content, and what's drawn over it (where it is and where
    /// the move put a copy of it).
    pub fn enable_scroll_shift(&mut self, scale_factor: ScaleFactor) {
        if scroll_shift_enabled_from_env() {
            self.shift.scale = Some(scale_factor.get());
        }
    }

    /// Tetogram: the pixels to move before drawing the frame, see [`Self::enable_scroll_shift`].
    pub fn scroll_shift(&self) -> Option<ScrollShift> {
        self.shift.result
    }

    /// Visit the tree of item and compute what are the dirty regions
    pub fn compute_dirty_regions(
        &mut self,
        component: &ItemTreeRc,
        origin: LogicalPoint,
        size: LogicalSize,
    ) {
        self.register_new_trackers();
        let initial_transform = euclid::Transform2D::translation(origin.x as f32, origin.y as f32);
        let state = ComputeDirtyRegionState {
            transform_to_screen: initial_transform,
            old_transform_to_screen: initial_transform,
            clipped: LogicalRect::from_size(size),
            must_refresh_children: false,
            plain: true,
            shifted: false,
        };
        self.visit_children(component, -1, &state);
    }

    /// Registers the rendering trackers that items got while being drawn to the children
    /// trackers of their parents, as visiting the parents' children would. When one is dirty
    /// already, the parent's children tracker is set dirty instead, to visit the item.
    fn register_new_trackers(&mut self) {
        let new_trackers = core::mem::take(&mut self.cache.borrow_mut().new_trackers);
        for item in new_trackers {
            let Some(item) = item.upgrade() else { continue };
            let Some(parent) = item.parent_item(ParentItemTraversalMode::StopAtPopups) else {
                continue;
            };
            let (item_ref, parent_ref) = (item.borrow(), parent.borrow());
            let mut cache = self.cache.borrow_mut();
            let Some(children_tracker) = parent_ref
                .cached_rendering_data_offset()
                .get_entry(&mut cache)
                .and_then(|entry| entry.children_tracker.take())
            else {
                continue;
            };
            if let Some(entry) = item_ref.cached_rendering_data_offset().get_entry(&mut cache) {
                for tracker in entry.rendering_trackers() {
                    if tracker.is_dirty() {
                        children_tracker.set_dirty();
                    } else {
                        tracker.register_as_dependency_of(children_tracker.as_ref());
                    }
                }
            }
            if let Some(parent_entry) =
                parent_ref.cached_rendering_data_offset().get_entry(&mut cache)
            {
                parent_entry.children_tracker = Some(children_tracker);
            }
        }
    }

    /// Visits the children of the item at `index` of `component` (-1: the tree's root) for
    /// [`Self::compute_dirty_regions`], and returns what they cover.
    fn visit_children(
        &mut self,
        component: &ItemTreeRc,
        index: isize,
        state: &ComputeDirtyRegionState,
    ) -> SubtreeSummary {
        let mut summary = SubtreeSummary::default();
        // The ranks of the children among their z-ordered siblings, see `visit_item`.
        let mut sibling_counters = SiblingCounters::default();
        let mut visitor =
            |component: &ItemTreeRc, index: u32, item: Pin<ItemRef>| -> VisitChildrenResult {
                summary.add(&self.visit_item(component, index, item, state, &mut sibling_counters));
                VisitChildrenResult::CONTINUE
            };
        vtable::new_vref!(let mut visitor : VRefMut<ItemVisitorVTable> for ItemVisitor = &mut visitor);
        VRc::borrow_pin(component).as_ref().visit_children_item(
            index,
            crate::item_tree::TraversalOrder::BackToFront,
            visitor,
        );
        summary
    }

    /// Compares the item with what was drawn of it, adds what changed to the dirty region, and
    /// visits its children unless nothing in them can have changed. Returns what the item and
    /// its children cover.
    fn visit_item(
        &mut self,
        component: &ItemTreeRc,
        index: u32,
        item: Pin<ItemRef>,
        state: &ComputeDirtyRegionState,
        sibling_counters: &mut SiblingCounters,
    ) -> SubtreeSummary {
        let mut new_state = *state;
        let item_rc = ItemRc::new(component.clone(), index);
        self.visited_items += 1;

        let my_sibling_index = sibling_counters.all;
        sibling_counters.all = my_sibling_index.saturating_add(1);

        let new_geom = CachedItemBoundingBoxAndTransform::new::<T>(
            &item_rc,
            &self.window_adapter,
            my_sibling_index,
        );
        let shift_enabled = self.shift.scale.is_some();
        if shift_enabled {
            new_state.plain = state.plain && !breaks_plain(item, &new_geom);
        }
        // Tetogram: the Flickable whose content scrolls with moved pixels (see
        // `Self::enable_scroll_shift`); whether the item is drawn, and a rectangle of one colour.
        let mut scroll_root = false;
        let draws;

        // The region the item covers on screen. It is kept in the cache entry so that
        // destroying the item's tree repaints it (see
        // `PartialRenderingState::free_graphics_resources`), and it doubles as the item's
        // current-position dirty rect in the branches below.
        let new_screen_rect = clipped_screen_rect(
            new_geom.bounding_rect(),
            &state.transform_to_screen,
            &state.clipped,
        )
        .unwrap_or_default();
        let is_backdrop_blur =
            T::SUPPORTS_BACKDROP_BLUR && ItemRef::downcast_pin::<BackdropBlur>(item).is_some();
        if is_backdrop_blur
            && !new_screen_rect.is_empty()
            && let Some(sampled) = screen_rect(new_geom.bounding_rect(), &state.transform_to_screen)
        {
            self.backdrop_blurs.push(sampled);
        }

        let rendering_data = item.cached_rendering_data_offset();
        let mut cache = self.cache.borrow_mut();

        let children = match rendering_data.get_entry(&mut cache) {
            Some(entry) => {
                let PartialRenderingCachedData { data: cached_geom, tracker, caret, .. } =
                    &mut *entry;
                let rendering_dirty = tracker.as_ref().is_some_and(|tr| tr.is_dirty());
                draws = tracker.is_some() || caret.is_some();

                // Repaint when the rank among the previously known siblings changed,
                // in either direction: two items cannot trade places in the stacking
                // order with both comparison ranks unchanged, and since an overlap is
                // within both items' rects, repainting the changed one(s) covers it.
                // Only a decrease is not enough: in a permutation of three or more
                // items a pair can flip while one member keeps its rank and the other
                // only rises. A saturated rank (>65535 siblings) always repaints.
                // The comparison rank counts only the items that already had a cache entry,
                // so that an appearing sibling does not shift the ranks of the existing items
                // (their overlap with the new sibling is covered by the new item's own dirty
                // rect), while two existing items can never trade places without at least one
                // comparison rank changing.
                let comparison_sibling_index = sibling_counters.known;
                sibling_counters.known = comparison_sibling_index.saturating_add(1);
                let old_sibling_index =
                    core::mem::replace(cached_geom.sibling_index(), my_sibling_index);
                let sibling_index_changed =
                    my_sibling_index == u16::MAX || comparison_sibling_index != old_sibling_index;
                new_state.must_refresh_children |= sibling_index_changed;

                let mut geometry_changed = !cached_geom.same_geometry(&new_geom);
                // Tetogram: in a Flickable whose pixels are moved, an item that moved with the
                // content is where its pixels are, see `Self::enable_scroll_shift`.
                let mut moved_with_content = false;
                if geometry_changed
                    && state.shifted
                    && same_on_screen(
                        cached_geom,
                        &new_geom,
                        &state.old_transform_to_screen,
                        &state.transform_to_screen,
                    )
                {
                    *cached_geom = new_geom.clone();
                    geometry_changed = false;
                    moved_with_content = true;
                }
                // Tetogram: in a Flickable whose pixels are moved, an `Empty` (such as the
                // content of the Flickable) draws nothing that would have to be repainted where
                // it was and where it is, only its children may.
                let marks_own_rect =
                    !(state.shifted && ItemRef::downcast_pin::<Empty>(item).is_some());
                if ItemRef::downcast_pin::<Clip>(item).is_some()
                    || ItemRef::downcast_pin::<Opacity>(item).is_some()
                    || ItemRef::downcast_pin::<Layer>(item).is_some()
                {
                    // When the opacity or the clip change, this will impact all the children, including
                    // the ones outside the element, regardless if they are themselves dirty or not.
                    // A layer that a renderer caches draws its children itself, past the partial
                    // renderer, so its children never get trackers of their own: a change in any of
                    // them only shows as the layer's tracker being dirty.
                    new_state.must_refresh_children |= rendering_dirty || geometry_changed;

                    if rendering_dirty {
                        // Destroy the tracker as we we might not re-render this clipped item but it would stay dirty
                        *tracker = None;
                    }
                }
                // The parent's children tracker (the current binding) learns about a change in
                // the item's rendering, dirty or not: when the item is drawn, the tracker is
                // evaluated anew but stays registered, and an item that isn't drawn has nothing
                // to show until something else changes.
                if let Some(tr) = &tracker {
                    tr.as_ref().register_as_dependency_to_current_binding();
                }
                // A `TextInput` whose caret or selection only changed repaints where they were
                // and where they are.
                let caret_changed = match &caret {
                    Some((caret_tracker, old_caret)) => {
                        caret_tracker.as_ref().register_as_dependency_to_current_binding();
                        caret_tracker.is_dirty().then_some(*old_caret)
                    }
                    None => None,
                };

                if geometry_changed {
                    let old_transform = cached_geom.transform();
                    let old_rect = *cached_geom.bounding_rect();
                    new_state.adjust_transforms_for_child(&new_geom.transform(), &old_transform);
                    *cached_geom = new_geom;
                    entry.screen_rect = new_screen_rect;
                    if let Some(flickable) = ItemRef::downcast_pin::<Flickable>(item) {
                        entry.content_offset = Some(content_offset(flickable));
                    }
                    drop(cache);
                    if marks_own_rect {
                        self.mark_dirty_rect(
                            &old_rect,
                            state.old_transform_to_screen,
                            &state.clipped,
                        );
                        self.dirty_region.add_rect(new_screen_rect);
                    }
                    Children::Visit(new_state)
                } else {
                    new_state.adjust_transforms_for_child(
                        &cached_geom.transform(),
                        &cached_geom.transform(),
                    );
                    if moved_with_content {
                        new_state.old_transform_to_screen = new_state.transform_to_screen;
                    }

                    let moved = state.must_refresh_children
                        || sibling_index_changed
                        || new_state.transform_to_screen != new_state.old_transform_to_screen;

                    let old_rect = *cached_geom.bounding_rect();
                    // A dirty item is drawn anew with its children in the clip of its parent.
                    if !rendering_dirty
                        && let CachedItemBoundingBoxAndTransform::ClipItem { geometry, .. } =
                            &cached_geom
                    {
                        new_state.clipped = new_state
                            .clipped
                            .intersection(
                                &state
                                    .transform_to_screen
                                    .outer_transformed_rect(&geometry.cast())
                                    .cast()
                                    .union(
                                        &state
                                            .old_transform_to_screen
                                            .outer_transformed_rect(&geometry.cast())
                                            .cast(),
                                    ),
                            )
                            .unwrap_or_default();
                    }
                    entry.screen_rect = new_screen_rect;

                    // Tetogram: a Flickable whose content offset changed may scroll by moving
                    // its pixels, see `Self::enable_scroll_shift`.
                    if let Some(flickable) = ItemRef::downcast_pin::<Flickable>(item) {
                        let offset = content_offset(flickable);
                        let previous = entry.content_offset.replace(offset);
                        if shift_enabled
                            && !moved
                            && !rendering_dirty
                            && let Some(previous) = previous
                            && previous != offset
                            && entry.children_state
                                == Some((new_state.transform_to_screen, new_state.clipped))
                            && let Some(delta) =
                                self.scroll_delta(state, &new_state, offset - previous)
                        {
                            // The pixels of the content move by `delta`: that's where the
                            // content was in the previous frame, as far as the frame's
                            // pixels tell.
                            new_state.old_transform_to_screen =
                                new_state.old_transform_to_screen.then_translate(delta.cast());
                            new_state.shifted = true;
                            scroll_root = true;
                            let clip = new_state.clipped;
                            let scale = self.shift.scale.unwrap_or(1.);
                            self.shift.scroll = Some(ScrollCandidate {
                                clip,
                                outer: device_aligned(clip, scale).0,
                                delta,
                                before: core::mem::take(&mut self.dirty_region),
                                inside: DirtyRegion::default(),
                                front: DirtyRegion::default(),
                                after_started: false,
                            });
                        }
                    }

                    // Nothing in the children can have changed when their tracker is clean,
                    // they are where they were (the same transform and clip), and nothing
                    // asks to repaint them all. Tetogram: in a Flickable whose pixels are
                    // moved, the children are where they were only when their pixels are
                    // there too: rows that the content moved past (such as the rows of an
                    // AnchoredListView keeping its anchor while rows load above it) stay on
                    // screen while their pixels moved, and each of them is drawn anew.
                    let children = if !rendering_dirty && new_state.clipped.is_empty() {
                        Children::Skip
                    } else if scroll_root {
                        Children::Visit(new_state)
                    } else if !new_state.must_refresh_children
                        && new_state.old_transform_to_screen == new_state.transform_to_screen
                        && !(T::SUPPORTS_BACKDROP_BLUR && entry.children.backdrop_blur)
                        && entry.children_tracker.as_ref().is_some_and(|tr| !tr.is_dirty())
                        && entry.children_state.as_ref().is_some_and(|(transform, clipped)| {
                            *transform == new_state.transform_to_screen
                                && *clipped == new_state.clipped
                        })
                    {
                        if let Some(tr) = &entry.children_tracker {
                            tr.as_ref().register_as_dependency_to_current_binding();
                        }
                        Children::Reuse(entry.children)
                    } else {
                        Children::Visit(new_state)
                    };
                    drop(cache);

                    if rendering_dirty || (moved && marks_own_rect) {
                        self.dirty_region.add_rect(new_screen_rect);
                    } else if let Some(old_caret) = caret_changed
                        && let Some(text_input) = ItemRef::downcast_pin::<TextInput>(item)
                    {
                        let new_caret = crate::properties::evaluate_no_tracking(|| {
                            text_input.caret_and_selection_rect(&self.window_adapter, &item_rc)
                        });
                        let item_transform = new_state.transform_to_screen;
                        self.mark_dirty_rect(&old_caret, item_transform, &state.clipped);
                        self.mark_dirty_rect(&new_caret, item_transform, &state.clipped);
                    }
                    if moved && marks_own_rect {
                        self.mark_dirty_rect(
                            &old_rect,
                            state.old_transform_to_screen,
                            &state.clipped,
                        );
                    }
                    children
                }
            }
            None => {
                draws = true;
                let mut cache_entry = PartialRenderingCachedData::new(new_geom.clone());
                cache_entry.screen_rect = new_screen_rect;
                cache_entry.content_offset =
                    ItemRef::downcast_pin::<Flickable>(item).map(content_offset);
                rendering_data.cache_index.set(cache.insert(cache_entry));
                rendering_data.cache_generation.set(cache.generation());
                drop(cache);

                new_state.adjust_transforms_for_child(&new_geom.transform(), &new_geom.transform());

                if let CachedItemBoundingBoxAndTransform::ClipItem { geometry, .. } = new_geom {
                    new_state.clipped = new_state
                        .clipped
                        .intersection(
                            &state
                                .transform_to_screen
                                .outer_transformed_rect(&geometry.cast())
                                .cast(),
                        )
                        .unwrap_or_default();
                }

                self.dirty_region.add_rect(new_screen_rect);
                if new_state.clipped.is_empty() {
                    Children::Skip
                } else {
                    Children::Visit(new_state)
                }
            }
        };

        if shift_enabled && !new_screen_rect.is_empty() {
            match rectangle_paint(item) {
                RectanglePaint::Nothing => {}
                RectanglePaint::UniformCover => self.note_drawn(new_screen_rect, state.plain),
                RectanglePaint::Other if draws => self.note_drawn(new_screen_rect, false),
                RectanglePaint::Other => {}
            }
        }

        let children = match children {
            Children::Reuse(children) => {
                if shift_enabled && !children.screen_rect.is_empty() {
                    self.note_drawn(children.screen_rect, false);
                }
                children
            }
            Children::Skip => {
                // Clipped away: the children aren't visited, and so aren't known.
                let mut cache = self.cache.borrow_mut();
                if let Some(entry) = rendering_data.get_entry(&mut cache) {
                    entry.children_state = None;
                    entry.children = SubtreeSummary::default();
                }
                SubtreeSummary::default()
            }
            Children::Visit(new_state) => {
                // The children are visited in their own tracker, which their geometries,
                // rendering trackers and models register to, and which registers to the
                // parent's: when anything in them changes, it is dirty, and so are the
                // trackers of all the ancestors.
                let children_tracker = {
                    let mut cache = self.cache.borrow_mut();
                    rendering_data.get_entry(&mut cache).map(|entry| {
                        entry
                            .children_tracker
                            .take()
                            .unwrap_or_else(|| Box::pin(PropertyTracker::default()))
                    })
                };
                let children = match &children_tracker {
                    Some(tracker) => tracker
                        .as_ref()
                        .evaluate(|| self.visit_children(component, index as isize, &new_state)),
                    None => self.visit_children(component, index as isize, &new_state),
                };
                let mut cache = self.cache.borrow_mut();
                if let Some(entry) = rendering_data.get_entry(&mut cache) {
                    entry.children_tracker = children_tracker;
                    entry.children_state = Some((new_state.transform_to_screen, new_state.clipped));
                    entry.children = children;
                }
                if scroll_root && let Some(scroll) = &mut self.shift.scroll {
                    // What's visited from now on is drawn over the content.
                    scroll.inside = core::mem::take(&mut self.dirty_region);
                    scroll.after_started = true;
                }
                children
            }
        };

        // Tetogram: a renderer may draw the children of a layer (a cached one, or a translucent
        // opacity) itself, past the partial renderer: they're drawn wherever the subtree is.
        if shift_enabled && !children.screen_rect.is_empty() && draws_children_as_layer(item) {
            self.note_drawn(children.screen_rect, false);
        }

        SubtreeSummary {
            screen_rect: union_of_non_empty(new_screen_rect, children.screen_rect),
            backdrop_blur: is_backdrop_blur || children.backdrop_blur,
        }
    }

    /// Tetogram: records that `rect` (on screen) is drawn, `cover` when as an opaque rectangle
    /// of one colour, see [`Self::enable_scroll_shift`].
    fn note_drawn(&mut self, rect: LogicalRect, cover: bool) {
        match &mut self.shift.scroll {
            None => self.shift.painted.push((rect, cover)),
            Some(scroll) if scroll.after_started => {
                if let Some(over) = rect.intersection(&scroll.outer) {
                    scroll.front.add_rect(over);
                }
            }
            Some(_) => {}
        }
    }

    /// Tetogram: how far the pixels of a Flickable's content can move for a scroll of
    /// `offset_change`, or `None` when they can't, see [`Self::enable_scroll_shift`]. `state` is
    /// the Flickable's, `children_state` that of its children.
    fn scroll_delta(
        &self,
        state: &ComputeDirtyRegionState,
        children_state: &ComputeDirtyRegionState,
        offset_change: LogicalVector,
    ) -> Option<LogicalVector> {
        let scale = self.shift.scale?;
        if self.shift.scroll.is_some()
            || !children_state.plain
            || state.shifted
            || state.must_refresh_children
            || !is_translation(&children_state.transform_to_screen)
        {
            return None;
        }
        let clip = children_state.clipped;
        // One axis, by whole device pixels, less than the visible size.
        let whole = |v: Coord, extent: Coord| -> Option<Coord> {
            let device = v as f32 * scale;
            let rounded = device.round();
            ((device - rounded).abs() < 1e-3 && (v as f32).abs() < extent as f32)
                .then(|| (rounded / scale) as Coord)
        };
        let delta = match (offset_change.x == 0 as Coord, offset_change.y == 0 as Coord) {
            (true, false) => LogicalVector::new(0 as Coord, whole(offset_change.y, clip.height())?),
            (false, true) => LogicalVector::new(whole(offset_change.x, clip.width())?, 0 as Coord),
            _ => return None,
        };
        if delta == LogicalVector::zero() || clip.is_empty() {
            return None;
        }
        // What's drawn behind the visible area must be one opaque rectangle of one colour
        // covering it: the last thing drawn there. When it covers the device pixels that the
        // edges of the area cut only in part, what's under them must be one colour too (along
        // an edge, a pixel is a mix of the same colours in the same proportion).
        let (outer, _) = device_aligned(clip, scale);
        let mut behind =
            self.shift.painted.iter().rev().filter(|(rect, _)| rect.intersects(&outer));
        let backdrop_uniform = match behind.next() {
            Some((rect, true)) if rect.contains_rect(&outer) => true,
            Some((rect, true)) if rect.contains_rect(&clip) => {
                behind.next().is_some_and(|(rect, cover)| *cover && rect.contains_rect(&outer))
            }
            _ => false,
        };
        let blurred = self.backdrop_blurs.iter().any(|blur| blur.intersects(&outer));
        (backdrop_uniform && !blurred).then_some(delta)
    }

    /// Tetogram: puts together the region to repaint for a scroll found by
    /// [`Self::compute_dirty_regions`] (see [`Self::enable_scroll_shift`]), with `force_dirty`,
    /// the region marked dirty besides the items (at its place in the previous frame). Returns
    /// the region whose pixels moved, which changed too.
    fn finish_scroll_shift(&mut self, force_dirty: &DirtyRegion, can_move: bool) -> DirtyRegion {
        self.shift.result = None;
        let (Some(mut scroll), Some(scale)) = (self.shift.scroll.take(), self.shift.scale) else {
            return DirtyRegion::default();
        };
        let after = core::mem::take(&mut self.dirty_region);
        let (outer, inner) = scroll.outer_and_inner(scale);
        // The image overlays (the dragged image, the cursor the renderer draws) are drawn over
        // everything, past the item tree: over the content, where they are. Where they were,
        // when they moved, was marked dirty besides the items.
        let window = crate::window::WindowInner::from_pub(self.window_adapter.window());
        for overlay in window.image_overlay_rects() {
            if let Some(over) = overlay.intersection(&outer) {
                scroll.front.add_rect(over);
            }
        }
        // What doesn't move with the content: what's behind it and over it, and what was marked
        // dirty besides the items.
        let outside = scroll.before.union(&after).union(force_dirty);
        let blurred = self.backdrop_blurs.iter().any(|blur| blur.intersects(&outer));
        if !can_move || blurred {
            // Repaint all of the visible area, as without moving pixels.
            self.dirty_region = outside.union(&scroll.inside);
            self.dirty_region.add_rect(outer);
            return DirtyRegion::default();
        }
        let delta = scroll.delta;
        let mut region = outside.union(&scroll.inside);
        // The copies of what doesn't move that the move put elsewhere in the visible area, and
        // what's drawn over the content where it is.
        let moved_copies = outside.intersection(outer).union(&scroll.front);
        region = region.union(&scroll.front);
        region = region.union(&moved_copies.translate(delta).intersection(outer));
        // The strip that the move uncovers, and the device pixels that the clip cuts at the
        // edges across the move (part content, part background, they don't move as a whole).
        let b = outer.to_box2d();
        let i = inner.to_box2d();
        let band = |x0: Coord, y0: Coord, x1: Coord, y1: Coord| {
            euclid::Box2D::new(LogicalPoint::new(x0, y0), LogicalPoint::new(x1.max(x0), y1.max(y0)))
                .to_rect()
        };
        let zero = 0 as Coord;
        let rect = if delta.y != zero {
            let (start, end) = if delta.y > zero {
                region.add_rect(band(b.min.x, b.min.y, b.max.x, i.min.y + delta.y));
                region.add_rect(band(b.min.x, i.max.y, b.max.x, b.max.y));
                (i.min.y + delta.y, i.max.y)
            } else {
                region.add_rect(band(b.min.x, b.min.y, b.max.x, i.min.y));
                region.add_rect(band(b.min.x, i.max.y + delta.y, b.max.x, b.max.y));
                (i.min.y, i.max.y + delta.y)
            };
            band(b.min.x, start, b.max.x, end)
        } else {
            let (start, end) = if delta.x > zero {
                region.add_rect(band(b.min.x, b.min.y, i.min.x + delta.x, b.max.y));
                region.add_rect(band(i.max.x, b.min.y, b.max.x, b.max.y));
                (i.min.x + delta.x, i.max.x)
            } else {
                region.add_rect(band(b.min.x, b.min.y, i.min.x, b.max.y));
                region.add_rect(band(i.max.x + delta.x, b.min.y, b.max.x, b.max.y));
                (i.min.x, i.max.x + delta.x)
            };
            band(start, b.min.y, end, b.max.y)
        };
        self.dirty_region = region;
        if rect.is_empty() {
            self.dirty_region.add_rect(outer);
            return DirtyRegion::default();
        }
        self.shift.result = Some(ScrollShift { rect, delta });
        outer.into()
    }

    /// Adds everything that each backdrop blur reading from `region` reads,
    /// because a blur changes as a whole when anything beneath it changes,
    /// and it must read the same freshly drawn pixels as in a full redraw.
    fn expand_to_backdrop_blurs(&self, mut region: DirtyRegion) -> DirtyRegion {
        let mut blurs = self.backdrop_blurs.clone();
        while let Some(index) = blurs.iter().position(|sampled| region.draw_intersects(*sampled)) {
            region.add_rect(blurs.swap_remove(index));
        }
        region
    }

    fn mark_dirty_rect(
        &mut self,
        rect: &LogicalRect,
        transform: ItemTransform,
        clip_rect: &LogicalRect,
    ) {
        if let Some(rect) = clipped_screen_rect(rect, &transform, clip_rect) {
            self.dirty_region.add_rect(rect);
        }
    }

    fn do_rendering(
        cache: &RefCell<PartialRendererCache>,
        rendering_data: &CachedRenderingData,
        item_rc: &ItemRc,
        render_fn: impl FnOnce(),
    ) {
        let mut cache = cache.borrow_mut();
        if let Some(entry) = rendering_data.get_entry(&mut cache) {
            let new_tracker = entry.tracker.is_none();
            entry
                .tracker
                .get_or_insert_with(|| Box::pin(PropertyTracker::default()))
                .as_ref()
                .evaluate(render_fn);
            if new_tracker {
                cache.new_trackers.push(item_rc.downgrade());
            }
        } else {
            // This item was created between the computation of the dirty region and the actual rendering.
            // Register a dependency to the geometry since this wasn't done before
            item_rc.geometry();
            render_fn();
        }
    }

    /// Tetogram: how many items the computation of the dirty region visited in this frame: those
    /// in which something changed and their ancestors, and the children of those that moved.
    pub fn visited_items(&self) -> usize {
        self.visited_items
    }

    /// Move the actual renderer
    pub fn into_inner(self) -> T {
        self.actual_renderer
    }

    /// Whether an item with this bounding rect is visible in the clip and dirty region.
    fn item_is_drawn(&self, item_bounding_rect: &LogicalRect) -> bool {
        self.get_current_clip().intersection(item_bounding_rect).is_some_and(|clipped_geom| {
            let screen_geom =
                self.current_transform().outer_transformed_rect(&clipped_geom.cast()).cast();
            self.dirty_region.draw_intersects(screen_geom)
        })
    }
}

macro_rules! forward_rendering_call {
    (fn $fn:ident($Ty:ty) $(-> $Ret:ty)?) => {
        fn $fn(&mut self, obj: Pin<&$Ty>, item_rc: &ItemRc, size: LogicalSize) $(-> $Ret)? {
            let mut ret = None;
            Self::do_rendering(&self.cache, &obj.cached_rendering_data, item_rc, || {
                ret = Some(self.actual_renderer.$fn(obj, item_rc, size));
            });
            ret.unwrap_or_default()
        }
    };
}

macro_rules! forward_rendering_call2 {
    (fn $fn:ident($Ty:ty) $(-> $Ret:ty)?) => {
        fn $fn(&mut self, obj: Pin<&$Ty>, item_rc: &ItemRc, size: LogicalSize, cache: &CachedRenderingData) $(-> $Ret)? {
            let mut ret = None;
            Self::do_rendering(&self.cache, &cache, item_rc, || {
                ret = Some(self.actual_renderer.$fn(obj, item_rc, size, &cache));
            });
            ret.unwrap_or_default()
        }
    };
}

impl<T: ItemRenderer + ItemRendererFeatures> ItemRenderer for PartialRenderer<'_, T> {
    fn skip_item_and_children(&mut self, item_rc: &ItemRc) -> bool {
        // Tetogram: the region that the item and its children covered at the last visit
        // of `compute_dirty_regions` (this frame's, or an earlier one when nothing in them
        // changed since) holds all they draw.
        let item = item_rc.borrow();
        let mut cache = self.cache.borrow_mut();
        item.cached_rendering_data_offset()
            .get_entry(&mut cache)
            .is_some_and(|entry| !self.dirty_region.draw_intersects(entry.subtree_screen_rect()))
    }

    fn filter_item(
        &mut self,
        item_rc: &ItemRc,
        window_adapter: &Rc<dyn WindowAdapter>,
    ) -> (bool, LogicalPoint, Option<LogicalSize>) {
        let item = item_rc.borrow();
        let rendering_data = item.cached_rendering_data_offset();

        // The entry is fresh: compute_dirty_regions() refreshes it every frame.
        let cached = {
            let mut cache = self.cache.borrow_mut();
            rendering_data.get_entry(&mut cache).map(|e| {
                let draw = self.item_is_drawn(e.data.bounding_rect());
                let offset = match &e.data {
                    CachedItemBoundingBoxAndTransform::RegularItem { offset, .. } => Some(*offset),
                    _ => None,
                };
                (draw, offset)
            })
        };

        // Items that are not drawn only need their origin; this skips e.g. shaping off-screen text.
        if let Some((false, Some(offset))) = cached {
            return (false, offset.to_point(), None);
        }

        // Query untracked, as the bounding rect calculation already registers a dependency on the geometry.
        let item_geometry = crate::properties::evaluate_no_tracking(|| item_rc.geometry());
        let draw = cached.map(|(draw, _)| draw).unwrap_or_else(|| {
            // The item was created between the computation of the dirty region and the
            // actual rendering.
            self.item_is_drawn(&item_rc.bounding_rect(&item_geometry, window_adapter))
        });

        (draw, item_geometry.origin, Some(item_geometry.size))
    }

    forward_rendering_call2!(fn draw_rectangle(dyn RenderRectangle));
    forward_rendering_call2!(fn draw_border_rectangle(dyn RenderBorderRectangle));
    forward_rendering_call2!(fn draw_window_background(dyn RenderRectangle));
    forward_rendering_call2!(fn draw_image(dyn RenderImage));
    forward_rendering_call2!(fn draw_text(dyn RenderText));
    fn draw_text_input(&mut self, obj: Pin<&TextInput>, item_rc: &ItemRc, size: LogicalSize) {
        // Tetogram: the caret and the selection are tracked apart from the rest of the item, see
        // `TextInput::caret_and_selection_rect`.
        let caret_tracker = {
            let mut cache = self.cache.borrow_mut();
            obj.cached_rendering_data.get_entry(&mut cache).map(|entry| {
                entry
                    .caret
                    .take()
                    .map_or_else(|| (Box::pin(PropertyTracker::default()), true), |c| (c.0, false))
            })
        };
        let Some((caret_tracker, new_tracker)) = caret_tracker else {
            Self::do_rendering(self.cache, &obj.cached_rendering_data, item_rc, || {
                self.actual_renderer.draw_text_input(obj, item_rc, size)
            });
            return;
        };
        let caret_rect = caret_tracker
            .as_ref()
            .evaluate(|| obj.caret_and_selection_rect(&self.window_adapter, item_rc));
        Self::do_rendering(self.cache, &obj.cached_rendering_data, item_rc, || {
            crate::items::with_caret_tracked_apart(|| {
                self.actual_renderer.draw_text_input(obj, item_rc, size)
            })
        });
        let mut cache = self.cache.borrow_mut();
        if let Some(entry) = obj.cached_rendering_data.get_entry(&mut cache) {
            entry.caret = Some((caret_tracker, caret_rect));
            if new_tracker {
                cache.new_trackers.push(item_rc.downgrade());
            }
        }
    }
    #[cfg(feature = "path")]
    forward_rendering_call!(fn draw_path(Path));
    forward_rendering_call!(fn draw_box_shadow(BoxShadow));
    forward_rendering_call!(fn draw_backdrop_blur(BackdropBlur));

    forward_rendering_call!(fn visit_clip(Clip) -> RenderingResult);
    forward_rendering_call!(fn visit_opacity(Opacity) -> RenderingResult);
    forward_rendering_call!(fn visit_layer(Layer) -> RenderingResult);

    fn combine_clip(&mut self, rect: LogicalRect, radius: LogicalBorderRadius) -> bool {
        self.actual_renderer.combine_clip(rect, radius)
    }

    fn get_current_clip(&self) -> LogicalRect {
        self.actual_renderer.get_current_clip()
    }

    fn translate(&mut self, distance: LogicalVector) {
        self.actual_renderer.translate(distance)
    }
    fn current_transform(&self) -> ItemTransform {
        self.actual_renderer.current_transform()
    }

    fn rotate(&mut self, angle_in_degrees: f32) {
        self.actual_renderer.rotate(angle_in_degrees)
    }

    fn scale(&mut self, x_factor: f32, y_factor: f32) {
        self.actual_renderer.scale(x_factor, y_factor)
    }

    fn apply_opacity(&mut self, opacity: f32) {
        self.actual_renderer.apply_opacity(opacity)
    }

    fn global_alpha_transparent(&self) -> bool {
        self.actual_renderer.global_alpha_transparent()
    }

    fn save_state(&mut self) {
        self.actual_renderer.save_state()
    }

    fn restore_state(&mut self) {
        self.actual_renderer.restore_state()
    }

    fn scale_factor(&self) -> ScaleFactor {
        self.actual_renderer.scale_factor()
    }

    fn draw_cached_pixmap(
        &mut self,
        item_rc: &ItemRc,
        update_fn: &dyn Fn(&mut dyn FnMut(u32, u32, &[u8])),
    ) {
        self.actual_renderer.draw_cached_pixmap(item_rc, update_fn)
    }

    fn draw_string(&mut self, string: &str, color: crate::Color) {
        self.actual_renderer.draw_string(string, color)
    }

    fn draw_image_direct(&mut self, image: crate::graphics::image::Image) {
        self.actual_renderer.draw_image_direct(image)
    }

    fn window(&self) -> &crate::window::WindowInner {
        self.actual_renderer.window()
    }

    fn as_any(&mut self) -> Option<&mut dyn core::any::Any> {
        self.actual_renderer.as_any()
    }
}

#[cfg(feature = "std")]
std::thread_local! {
    static LAST_VISITED_ITEMS: Cell<usize> = const { Cell::new(0) };
    static LAST_FRAME: RefCell<(DirtyRegion, Option<ScrollShift>)> = RefCell::default();
}

/// Tetogram: the region that the last [`PartialRenderingState::apply_dirty_region`] of this
/// thread left to draw, and the pixels it moved (see [`PartialRenderer::enable_scroll_shift`]).
/// For tests and benchmarks.
#[cfg(feature = "std")]
#[doc(hidden)]
pub fn last_repaint() -> (DirtyRegion, Option<ScrollShift>) {
    LAST_FRAME.with(|frame| frame.borrow().clone())
}

/// Tetogram: how many items the last [`PartialRenderingState::apply_dirty_region`] of this thread
/// visited, see [`PartialRenderer::visited_items`]. For tests.
#[cfg(feature = "std")]
#[doc(hidden)]
pub fn last_visited_items() -> usize {
    LAST_VISITED_ITEMS.with(|count| count.get())
}

/// This struct holds the state of the partial renderer between different frames, in particular the cache of the bounding rect
/// of each item. This permits a more fine-grained computation of the region that needs to be repainted.
#[derive(Default)]
pub struct PartialRenderingState {
    partial_cache: RefCell<PartialRendererCache>,
    /// This is the area which we are going to redraw in the next frame, no matter if the items are dirty or not
    force_dirty: RefCell<DirtyRegion>,
    /// Force a redraw in the next frame, no matter what's dirty. Use only as a last resort.
    force_screen_refresh: Cell<bool>,
}

impl PartialRenderingState {
    /// Creates a partial renderer that's initialized with the partial rendering caches maintained in this state structure.
    /// Call [`Self::apply_dirty_region`] after this function to compute the correct partial rendering region.
    pub fn create_partial_renderer<T: ItemRenderer + ItemRendererFeatures>(
        &self,
        renderer: T,
    ) -> PartialRenderer<'_, T> {
        PartialRenderer::new(&self.partial_cache, DirtyRegion::default(), renderer)
    }

    /// Compute the correct partial rendering region based on the components to be drawn, the bounding rectangles of
    /// changes items within, and the current repaint buffer type. Returns the computed dirty region just for this frame.
    /// Tetogram: with pixels moved for a scroll (see [`PartialRenderer::enable_scroll_shift`]),
    /// the region returned holds the moved pixels too (they changed), while the partial
    /// renderer's dirty region (what's drawn) doesn't.
    /// The provided buffer_dirty_region specifies which area of the buffer is known to *additionally* require repainting,
    /// where `None` means that buffer is not known to be dirty beyond what applies to this frame (reused buffer).
    pub fn apply_dirty_region<T: ItemRenderer + ItemRendererFeatures>(
        &self,
        partial_renderer: &mut PartialRenderer<'_, T>,
        components: &[(ItemTreeWeak, LogicalPoint)],
        logical_window_size: LogicalSize,
        dirty_region_of_existing_buffer: Option<DirtyRegion>,
    ) -> DirtyRegion {
        for (component, origin) in components {
            if let Some(component) = crate::item_tree::ItemTreeWeak::upgrade(component) {
                partial_renderer.compute_dirty_regions(&component, *origin, logical_window_size);
            }
        }

        #[cfg(feature = "std")]
        LAST_VISITED_ITEMS.with(|count| count.set(partial_renderer.visited_items));

        let screen_region = LogicalRect::from_size(logical_window_size);

        // Collect the regions accumulated in `force_dirty` (destroyed item trees,
        // `mark_dirty_region` calls) only now: repeater instances are dropped by
        // `ensure_tree_instantiated` inside `draw_contents`, after the partial renderer
        // for the frame was already created.
        let force_dirty = self.force_dirty.take();
        // Tetogram: pixels move only in a buffer that holds the previous frame as a whole.
        let can_move = !self.force_screen_refresh.get()
            && dirty_region_of_existing_buffer.as_ref().is_none_or(|r| r.iter().next().is_none());
        let moved = partial_renderer.finish_scroll_shift(&force_dirty, can_move);
        partial_renderer.dirty_region = partial_renderer.dirty_region.union(&force_dirty);

        if self.force_screen_refresh.take() {
            partial_renderer.dirty_region = screen_region.into();
        }

        let region_to_repaint =
            partial_renderer.expand_to_backdrop_blurs(partial_renderer.dirty_region.clone());

        partial_renderer.dirty_region = match dirty_region_of_existing_buffer {
            Some(dirty_region) => {
                partial_renderer.expand_to_backdrop_blurs(region_to_repaint.union(&dirty_region))
            }
            None => region_to_repaint.clone(),
        }
        .intersection(screen_region);

        #[cfg(feature = "std")]
        LAST_FRAME.with(|frame| {
            *frame.borrow_mut() =
                (partial_renderer.dirty_region.clone(), partial_renderer.shift.result)
        });

        // The moved pixels changed too.
        region_to_repaint.union(&moved)
    }

    /// Add the specified region to the list of regions to include in the next rendering.
    pub fn mark_dirty_region(&self, region: DirtyRegion) {
        self.force_dirty.replace_with(|r| r.union(&region));
    }

    /// Call this from your renderer's `free_graphics_resources` function to ensure that the cached item geometries
    /// are cleared for the destroyed items in the item tree, and that the screen region the tree
    /// covered is repainted in the next frame.
    pub fn free_graphics_resources(
        &self,
        _component: crate::item_tree::ItemTreeRef,
        items: &mut dyn Iterator<Item = Pin<ItemRef<'_>>>,
    ) {
        // The trackers are dropped after the cache is released: dropping one may run code.
        let mut released = alloc::vec::Vec::new();
        let mut region = LogicalRect::default();
        {
            let mut cache = self.partial_cache.borrow_mut();
            for item in items {
                if let Some(entry) = item.cached_rendering_data_offset().release(&mut cache) {
                    region = union_of_non_empty(region, entry.screen_rect);
                    released.push(entry);
                }
            }
        }
        self.force_dirty.borrow_mut().add_rect(region);
        drop(released);
    }

    /// Tetogram: the number of items the cache knows (that were visited at least once and still
    /// exist).
    pub fn cached_items(&self) -> usize {
        self.partial_cache.borrow().slab.len()
    }

    /// Clears the partial rendering cache. Use this for example when the entire underlying window surface changes.
    pub fn clear_cache(&self) {
        self.partial_cache.borrow_mut().clear();
    }

    /// Force re-rendering of the entire window region the next time a partial renderer is created.
    pub fn force_screen_refresh(&self) {
        self.force_screen_refresh.set(true);
    }
}

#[test]
fn dirty_region_ignores_empty_rects() {
    // `compute_dirty_regions` feeds the empty rect of an invisible item into
    // `add_rect`; it must not drag the region towards the empty rect's origin.
    let mut region = DirtyRegion::default();
    region.add_rect(LogicalRect::default());
    assert_eq!(region.iter().count(), 0);
    let real = LogicalRect::new(LogicalPoint::new(10., 10.), LogicalSize::new(16., 16.));
    region.add_rect(real);
    region.add_rect(LogicalRect::default());
    assert_eq!(region.bounding_rect(), real);
}

#[test]
fn dirty_region_no_intersection() {
    let mut region = DirtyRegion::default();
    region.add_rect(LogicalRect::new(LogicalPoint::new(10., 10.), LogicalSize::new(16., 16.)));
    region.add_rect(LogicalRect::new(LogicalPoint::new(100., 100.), LogicalSize::new(16., 16.)));
    region.add_rect(LogicalRect::new(LogicalPoint::new(200., 100.), LogicalSize::new(16., 16.)));
    let i = region
        .intersection(LogicalRect::new(LogicalPoint::new(50., 50.), LogicalSize::new(10., 10.)));
    assert_eq!(i.iter().count(), 0);
}
