// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tetogram: the layout of an `AnchoredListView`, a ListView for chat histories.
//!
//! The standard ListView keeps only the average height of the rows it created, so the scroll
//! position and the scrollbar drift whenever that average changes, and a row inserted or grown
//! above the viewport moves what is visible. A chat history needs the opposite (like Telegram
//! Desktop's `History::scrollTopItem` + `scrollTopOffset`):
//!
//! - the height of every row that was ever laid out is remembered ([`HeightCache`], prefix sums
//!   in a Fenwick tree), unmeasured rows are estimated by `estimated-row-height` or the average;
//! - the scroll position is an [`Anchor`]: a row and the offset of the viewport's top edge from
//!   that row's top, or the end of the content. Rows inserted, removed or resized above the anchor
//!   change `content-y` by exactly their height, so what is visible stays where it is;
//! - when the anchor is the end (`stick-to-end`), content growing at the end stays in view;
//! - content shorter than the viewport can sit at its end (`align-to-end`);
//! - a list can stick to its start instead (`stick-to-start`, a chat list like Telegram
//!   Desktop's `Dialogs::Widget` on `dialogMoved`): rows inserted at the viewport's top edge
//!   when it's at the top of a row show there, so a list at its start stays at its start, and
//!   when the row at the edge itself is removed (moves up), the view keeps its pixel position;
//! - `scroll-to-row` / `scroll-to-end` fly to a row relative to that row, so measuring rows on the
//!   way doesn't miss the target (Telegram Desktop's `animatedScrollToItem`); a far target jumps
//!   to `scroll-jump-distance` before it first.
//!
//! Whatever else moves `content-y` (a drag, the wheel, the scrollbar, flick inertia, a binding)
//! moves the anchor by the same distance; the flick physics are incremental, so the anchor
//! compensation in the middle of a flick doesn't stop it.
//!
//! A model change renumbers the rows at once, but `content-y` only moves with the next layout
//! pass. Until then the geometry queries (`row-at`, `row-top`, and so `first-visible-row`,
//! `last-visible-row`, `visible-range-changed`) answer in the coordinates of the `content-y` that
//! is still set: shifted by how far the pass will move the content
//! ([`AnchoredState::pending_shift`]), so that they always give the new numbers of the rows that
//! are on screen, never the rows that took their old numbers.
//!
//! The standard ListView's algorithm (`update_visible_instances`) is not used at all for an
//! `AnchoredListView`; only the instance storage ([`RepeaterInstanceOps`]) and the model change
//! notifications are shared.

use super::{
    ListViewProperties, RepeatedItemTree, Repeater, RepeaterInner, RepeaterInstanceOps,
    RepeaterLayoutState, RepeaterTypedOps, RustRepeaterOps, TypedListViewProps,
    ensure_children_instantiated,
};
use crate::animations::EasingCurve;
use crate::item_tree::ItemWeak;
use crate::items::{Flickable, ItemRc, ScrollBehavior};
use crate::lengths::LogicalLength;
use crate::model::Model;
use crate::{Coord, Property};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::pin::Pin;

/// The `AnchoredListView` properties that its layout reads, other than the ListView ones
/// ([`ListViewProperties`]). In the order of the compiler's list of them.
pub struct AnchoredListViewProps<'a> {
    pub stick_to_end: Pin<&'a Property<bool>>,
    pub can_stick: Pin<&'a Property<bool>>,
    pub stick_threshold: Pin<&'a Property<LogicalLength>>,
    pub align_to_end: Pin<&'a Property<bool>>,
    pub content_padding_top: Pin<&'a Property<LogicalLength>>,
    pub content_padding_bottom: Pin<&'a Property<LogicalLength>>,
    pub cache_extent: Pin<&'a Property<LogicalLength>>,
    pub estimated_row_height: Pin<&'a Property<LogicalLength>>,
    pub end_growth_duration: Pin<&'a Property<i64>>,
    pub end_growth_easing: Pin<&'a Property<EasingCurve>>,
    pub scroll_duration: Pin<&'a Property<i64>>,
    pub scroll_easing: Pin<&'a Property<EasingCurve>>,
    pub scroll_jump_easing: Pin<&'a Property<EasingCurve>>,
    pub scroll_jump_distance: Pin<&'a Property<LogicalLength>>,
    pub stick_to_start: Pin<&'a Property<bool>>,
}

/// The values of the `AnchoredListView` properties other than `stick-to-end`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnchoredListViewConfig {
    pub can_stick: bool,
    pub stick_threshold: f32,
    pub align_to_end: bool,
    pub padding_top: f32,
    pub padding_bottom: f32,
    pub cache_extent: f32,
    pub estimated_row_height: f32,
    /// In milliseconds.
    pub end_growth_duration: i64,
    pub end_growth_easing: EasingCurve,
    /// In milliseconds.
    pub scroll_duration: i64,
    pub scroll_easing: EasingCurve,
    pub scroll_jump_easing: EasingCurve,
    pub scroll_jump_distance: f32,
    pub stick_to_start: bool,
}

/// Access to the `AnchoredListView` properties, like [`ListViewProperties`]: typed properties in
/// generated code ([`AnchoredListViewProps`]), `Value`s in the interpreter.
pub trait AnchoredListViewProperties {
    fn stick_to_end(&self) -> bool;
    fn set_stick_to_end(&self, value: bool);
    fn config(&self) -> AnchoredListViewConfig;
    /// Registers the properties as dependencies of the current binding evaluation.
    fn register_as_dependencies(&self) {
        let _ = self.stick_to_end();
        let _ = self.config();
    }
}

impl AnchoredListViewProperties for AnchoredListViewProps<'_> {
    fn stick_to_end(&self) -> bool {
        self.stick_to_end.get()
    }
    fn set_stick_to_end(&self, value: bool) {
        self.stick_to_end.set(value)
    }
    fn config(&self) -> AnchoredListViewConfig {
        AnchoredListViewConfig {
            can_stick: self.can_stick.get(),
            stick_threshold: self.stick_threshold.get().get() as f32,
            align_to_end: self.align_to_end.get(),
            padding_top: self.content_padding_top.get().get() as f32,
            padding_bottom: self.content_padding_bottom.get().get() as f32,
            cache_extent: self.cache_extent.get().get() as f32,
            estimated_row_height: self.estimated_row_height.get().get() as f32,
            end_growth_duration: self.end_growth_duration.get(),
            end_growth_easing: self.end_growth_easing.get(),
            scroll_duration: self.scroll_duration.get(),
            scroll_easing: self.scroll_easing.get(),
            scroll_jump_easing: self.scroll_jump_easing.get(),
            scroll_jump_distance: self.scroll_jump_distance.get().get() as f32,
            stick_to_start: self.stick_to_start.get(),
        }
    }
}

/// The queries of the `anchored-geometry` function of the `AnchoredListView` widget.
mod query {
    pub const ROW_TOP: i32 = 0;
    pub const ROW_HEIGHT: i32 = 1;
    pub const ROW_AT: i32 = 2;
    pub const ROW_MEASURED: i32 = 3;
    pub const ROW_COUNT: i32 = 4;
    pub const FLYING: i32 = 5;
}

/// `row` of the `anchored-scroll` function of the widget, besides a row index.
mod scroll_target {
    pub const END: i32 = -1;
    pub const STOP: i32 = -2;
}

/// Where `scroll-to-row` puts the row, the `RowAlign` of the widget.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum RowAlign {
    Top,
    Center,
    Bottom,
    /// Top or bottom, whichever is closer; no scroll if the row is fully visible.
    Nearest,
}

impl RowAlign {
    fn from_i32(value: i32) -> Self {
        match value {
            1 => Self::Center,
            2 => Self::Bottom,
            3 => Self::Nearest,
            _ => Self::Top,
        }
    }

    /// The top of a row of `height` in a viewport of `viewport` with this alignment.
    fn row_position(self, height: f32, viewport: f32) -> f32 {
        match self {
            Self::Top | Self::Nearest => 0.,
            Self::Center => ((viewport - height) / 2.).max(0.),
            Self::Bottom => (viewport - height).max(0.),
        }
    }
}

/// The heights of the rows: measured ones, and the sums of the heights above each row.
///
/// Two Fenwick trees over the rows: the sum of the measured heights and the number of measured
/// rows. An unmeasured row counts as `estimate`, so the estimate can change without a rebuild.
#[derive(Default, Debug)]
pub(super) struct HeightCache {
    /// NaN for a row that wasn't measured.
    heights: Vec<f32>,
    /// 1-based Fenwick tree of the measured heights.
    sums: Vec<f64>,
    /// 1-based Fenwick tree of the number of measured rows.
    counts: Vec<u32>,
    measured_sum: f64,
    measured_count: usize,
}

impl HeightCache {
    pub(super) fn len(&self) -> usize {
        self.heights.len()
    }

    /// Forgets all heights, for `count` rows.
    pub(super) fn reset(&mut self, count: usize) {
        self.heights.clear();
        self.heights.resize(count, f32::NAN);
        self.rebuild();
    }

    /// Replaces `remove` rows at `index` with `add` unmeasured rows.
    pub(super) fn splice(&mut self, index: usize, remove: usize, add: usize) {
        let index = index.min(self.heights.len());
        let remove = remove.min(self.heights.len() - index);
        self.heights.splice(index..index + remove, core::iter::repeat_n(f32::NAN, add));
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let n = self.heights.len();
        self.sums.clear();
        self.sums.resize(n + 1, 0.);
        self.counts.clear();
        self.counts.resize(n + 1, 0);
        self.measured_sum = 0.;
        self.measured_count = 0;
        for (i, h) in self.heights.iter().enumerate() {
            let node = i + 1;
            if !h.is_nan() {
                self.sums[node] += *h as f64;
                self.counts[node] += 1;
                self.measured_sum += *h as f64;
                self.measured_count += 1;
            }
            let parent = node + lowest_bit(node);
            if parent <= n {
                self.sums[parent] += self.sums[node];
                self.counts[parent] += self.counts[node];
            }
        }
    }

    pub(super) fn get(&self, row: usize) -> Option<f32> {
        self.heights.get(row).copied().filter(|h| !h.is_nan())
    }

    /// Records the measured height of `row`. Returns whether it changed.
    pub(super) fn set(&mut self, row: usize, height: f32) -> bool {
        let Some(old) = self.heights.get(row).copied() else { return false };
        if old == height {
            return false;
        }
        let (delta, count_delta) =
            if old.is_nan() { (height as f64, 1i32) } else { (height as f64 - old as f64, 0) };
        self.heights[row] = height;
        self.measured_sum += delta;
        self.measured_count = (self.measured_count as i32 + count_delta) as usize;
        let mut node = row + 1;
        while node < self.sums.len() {
            self.sums[node] += delta;
            self.counts[node] = (self.counts[node] as i32 + count_delta) as u32;
            node += lowest_bit(node);
        }
        true
    }

    /// The average of the measured heights, if any.
    pub(super) fn average(&self) -> Option<f32> {
        (self.measured_count > 0).then(|| (self.measured_sum / self.measured_count as f64) as f32)
    }

    /// The height of `row`, `estimate` if it wasn't measured.
    pub(super) fn height(&self, row: usize, estimate: f32) -> f32 {
        self.get(row).unwrap_or(estimate)
    }

    /// The sum of the heights of the rows above `row`.
    pub(super) fn top(&self, row: usize, estimate: f32) -> f64 {
        let row = row.min(self.heights.len());
        let (mut sum, mut count) = (0f64, 0u32);
        let mut node = row;
        while node > 0 {
            sum += self.sums[node];
            count += self.counts[node];
            node -= lowest_bit(node);
        }
        sum + estimate as f64 * (row as u32 - count) as f64
    }

    /// The sum of all heights.
    pub(super) fn total(&self, estimate: f32) -> f64 {
        self.measured_sum + estimate as f64 * (self.heights.len() - self.measured_count) as f64
    }

    /// The row at `y` (from the top of the first row): the first row whose bottom is below `y`,
    /// clamped to the rows. `None` without rows.
    pub(super) fn row_at(&self, y: f64, estimate: f32) -> Option<usize> {
        let n = self.heights.len();
        if n == 0 {
            return None;
        }
        let (mut position, mut above) = (0usize, 0f64);
        let mut step = 1usize << (usize::BITS - 1 - n.leading_zeros());
        while step > 0 {
            let next = position + step;
            if next <= n {
                let node_height =
                    self.sums[next] + estimate as f64 * (step as u32 - self.counts[next]) as f64;
                if above + node_height <= y {
                    position = next;
                    above += node_height;
                }
            }
            step >>= 1;
        }
        Some(position.min(n - 1))
    }
}

fn lowest_bit(i: usize) -> usize {
    i & i.wrapping_neg()
}

/// What keeps its place in the viewport when the content changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Anchor {
    /// The viewport's top edge is `offset` below the top of `row`.
    Row { row: usize, offset: f32 },
    /// The viewport's top edge is `offset` (≤ 0) below the top of the last screen:
    /// `stick-to-end`. A non-zero offset is the start of a scroll to the end.
    End { offset: f32 },
}

/// A `scroll-to-row` / `scroll-to-end` / `stop-scrolling` call, done by the next layout pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ScrollRequest {
    Row { row: usize, align: RowAlign, offset: f32, smooth: bool },
    End { smooth: bool },
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum FlightTarget {
    /// `offset` is how far below its alignment the row ends up.
    Row {
        row: usize,
        align: RowAlign,
        offset: f32,
    },
    End,
}

/// A smooth scroll, relative to its target row (or the end), so that measured rows on the way
/// don't make it miss the target.
#[derive(Clone, Debug, PartialEq)]
struct Flight {
    target: FlightTarget,
    /// The distance of the viewport's top edge from where the target puts it, at the start.
    from: f32,
    /// In milliseconds of the animation tick; `None` until the first frame.
    start: Option<u64>,
    duration: u64,
    easing: EasingCurve,
}

/// The state of an `AnchoredListView` between layout passes.
#[derive(Debug)]
pub(super) struct AnchoredState {
    heights: HeightCache,
    anchor: Option<Anchor>,
    /// The `content-y` that the last pass wrote, to tell when something else moved the content.
    written_content_y: Option<f32>,
    /// The `stick-to-end` that the last pass saw or wrote, to tell when something else set it.
    seen_stick_to_end: Option<bool>,
    /// The top padding of the last pass, including the room that `align-to-end` adds.
    padding_top: f32,
    content_height: f32,
    viewport_height: f32,
    /// The height that unmeasured rows count as.
    estimate: f32,
    flight: Option<Flight>,
    request: Option<ScrollRequest>,
    /// Rows were added after the last row since the last pass.
    appended: bool,
    /// `stick-to-start` of the last pass.
    stick_to_start: bool,
    /// With `stick-to-start`, the anchor row was removed since the last pass: the viewport's
    /// top edge stays here (in content coordinates) rather than at a row.
    kept_view_top: Option<f32>,
    /// How far the next layout pass moves the viewport's top edge up in the content, for the
    /// model changes since the last pass (rows removed above the anchor make it positive, rows
    /// inserted there negative). The queries add it to the tops of the rows, so that they agree
    /// with the `content-y` that the last pass wrote and that is still set.
    pending_shift: f32,
    /// The config of the last pass, to recompute the content geometry on model changes.
    config: Option<AnchoredListViewConfig>,
    /// `max_view_top` as of the last pass: where the content ended on screen.
    written_end: f32,
    /// `content-y` was driven by a binding in the last pass (not clamped to the content).
    content_y_driven: bool,
}

impl Default for AnchoredState {
    fn default() -> Self {
        Self {
            heights: HeightCache::default(),
            anchor: None,
            written_content_y: None,
            seen_stick_to_end: None,
            padding_top: 0.,
            content_height: 0.,
            viewport_height: 0.,
            estimate: 0.,
            flight: None,
            request: None,
            appended: false,
            stick_to_start: false,
            kept_view_top: None,
            pending_shift: 0.,
            config: None,
            written_end: 0.,
            content_y_driven: false,
        }
    }
}

/// What a layout pass did.
#[derive(Default, Debug, Clone, Copy)]
pub(super) struct LayoutOutcome {
    /// Instances were created.
    pub(super) created: bool,
    /// The geometry that the queries return changed.
    pub(super) geometry_changed: bool,
}

/// Rows beyond this many past the viewport aren't instantiated, whatever their heights.
const MAX_INSTANCES: usize = 4096;
/// Unmeasured rows count as at least this high, so that a viewport never needs countless rows.
const MIN_ESTIMATE: f32 = 1.;
/// Movements of `content-y` smaller than this are rounding, not scrolling.
const EPSILON: f32 = 0.01;

impl AnchoredState {
    fn row_count(&self) -> usize {
        self.heights.len()
    }

    /// The top of `row` in content coordinates (with the paddings).
    fn row_top(&self, row: usize) -> f32 {
        self.padding_top + self.heights.top(row, self.estimate) as f32
    }

    fn max_view_top(&self) -> f32 {
        (self.content_height - self.viewport_height).max(0.)
    }

    /// The top of the viewport in content coordinates that `anchor` gives.
    fn view_top_for(&self, anchor: Anchor) -> f32 {
        match anchor {
            Anchor::End { offset } => self.max_view_top() + offset,
            Anchor::Row { row, offset } => self.row_top(row) + offset,
        }
    }

    /// The anchor for the viewport's top edge at `view_top`: the row there.
    fn row_anchor_at(&self, view_top: f32) -> Anchor {
        let row = self
            .heights
            .row_at((view_top - self.padding_top) as f64, self.estimate)
            .unwrap_or_default();
        Anchor::Row { row, offset: view_top - self.row_top(row) }
    }

    /// Recomputes the estimate, the paddings and the content height from the heights.
    fn update_content_geometry(&mut self, config: &AnchoredListViewConfig) {
        self.estimate = if config.estimated_row_height > 0. {
            config.estimated_row_height
        } else {
            self.heights.average().unwrap_or(0.)
        }
        .max(MIN_ESTIMATE);
        let rows = self.heights.total(self.estimate) as f32;
        let natural = config.padding_top + rows + config.padding_bottom;
        let room = if config.align_to_end && natural < self.viewport_height {
            self.viewport_height - natural
        } else {
            0.
        };
        self.padding_top = config.padding_top + room;
        self.content_height = natural + room;
    }

    /// The viewport's top edge (in content coordinates) that the next layout pass gives before it
    /// measures any row, if nothing else moves the content: where the model changes since the
    /// last pass put it. Follows the steps of [`Self::layout`] up to the measuring.
    fn next_view_top(&self) -> Option<f32> {
        let written = self.written_content_y?;
        let config = self.config.as_ref()?;
        let view_top = match self.anchor? {
            // A view at the start of the content stays there.
            Anchor::Row { .. }
                if self.stick_to_start && self.flight.is_none() && written >= -EPSILON =>
            {
                0.
            }
            Anchor::Row { .. } if self.kept_view_top.is_some() => {
                self.kept_view_top.unwrap_or_default()
            }
            // Content growing at the end slides in from where the view was.
            Anchor::End { offset }
                if self.appended && config.end_growth_duration > 0 && self.flight.is_none() =>
            {
                let old_view_top = self.written_end + offset;
                if self.max_view_top() - old_view_top > EPSILON {
                    old_view_top
                } else {
                    self.max_view_top() + offset
                }
            }
            anchor => self.view_top_for(anchor),
        };
        Some(if self.content_y_driven { view_top } else { view_top.clamp(0., self.max_view_top()) })
    }

    /// Implements the [`ModelChangeListener`](super::ModelChangeListener) notifications.
    pub(super) fn row_added(&mut self, index: usize, count: usize) {
        let view_top = self.next_view_top();
        self.insert_rows(index, count);
        self.model_changed(view_top);
    }

    pub(super) fn row_removed(&mut self, index: usize, count: usize) {
        let view_top = self.next_view_top();
        self.remove_rows(index, count);
        self.model_changed(view_top);
    }

    /// After a model change: the content geometry with the new rows, and how far the next pass
    /// moves the content from where it was before the change (`old_view_top`).
    fn model_changed(&mut self, old_view_top: Option<f32>) {
        if let Some(config) = self.config.take() {
            self.update_content_geometry(&config);
            self.config = Some(config);
        }
        if let (Some(old), Some(new)) = (old_view_top, self.next_view_top()) {
            self.pending_shift += old - new;
        }
    }

    fn insert_rows(&mut self, index: usize, count: usize) {
        let old_count = self.row_count();
        self.heights.splice(index, 0, count);
        if index >= old_count && old_count > 0 {
            self.appended = true;
        }
        let shift = |row: &mut usize| {
            if index <= *row && old_count > 0 {
                *row += count;
            }
        };
        // With `stick-to-start`, rows inserted at the viewport's top edge, when it's at the top
        // of the anchor row (or above the first row), show at the edge. The anchor doesn't
        // follow the rows either while the view keeps its place in pixels.
        let follows = match self.anchor {
            Some(Anchor::Row { row, offset }) => {
                self.kept_view_top.is_none()
                    && !(self.stick_to_start && index == row && offset <= EPSILON)
            }
            _ => false,
        };
        if follows && let Some(Anchor::Row { row, .. }) = &mut self.anchor {
            shift(row);
        }
        if let Some(Flight { target: FlightTarget::Row { row, .. }, .. }) = &mut self.flight {
            shift(row);
        }
        if let Some(ScrollRequest::Row { row, .. }) = &mut self.request {
            shift(row);
        }
    }

    fn remove_rows(&mut self, index: usize, count: usize) {
        let old_count = self.row_count();
        let count = count.min(old_count.saturating_sub(index));
        if count == 0 {
            return;
        }
        // A row anchor in the removed rows moves to the first row after them.
        let shift = |row: &mut usize| -> bool {
            if *row >= index + count {
                *row -= count;
                false
            } else if *row >= index {
                *row = index.min((old_count - count).saturating_sub(1));
                true
            } else {
                false
            }
        };
        if self.stick_to_start
            && self.kept_view_top.is_none()
            && let Some(anchor @ Anchor::Row { row, .. }) = self.anchor
            && row >= index
            && row < index + count
        {
            // Like Telegram Desktop's chat list, which keeps its `scrollTop` unless a row moves
            // up past the top edge: when the row at the edge moves up (a chat with a new
            // message), what's below it stays and the rows above come down into its place.
            self.kept_view_top = Some(self.view_top_for(anchor));
        } else if self.kept_view_top.is_none()
            && let Some(Anchor::Row { row, offset }) = &mut self.anchor
            && shift(row)
        {
            *offset = 0.;
        }
        let mut flight_gone = false;
        if let Some(Flight { target: FlightTarget::Row { row, .. }, .. }) = &mut self.flight {
            flight_gone = shift(row);
        }
        if flight_gone {
            self.flight = None;
        }
        if let Some(ScrollRequest::Row { row, .. }) = self.request
            && row >= index
            && row < index + count
        {
            self.request = None;
        } else if let Some(ScrollRequest::Row { row, .. }) = &mut self.request
            && *row >= index + count
        {
            *row -= count;
        }
        self.heights.splice(index, count, 0);
    }

    pub(super) fn reset(&mut self) {
        let stick = self.seen_stick_to_end;
        *self = Self { seen_stick_to_end: stick, ..Self::default() };
    }

    pub(super) fn scroll(&mut self, request: ScrollRequest) {
        self.request = Some(request);
    }

    /// Answers a query of the widget's `anchored-geometry` function, in the coordinates of the
    /// `content-y` that the last pass wrote (see [`Self::pending_shift`]).
    pub(super) fn query(&self, op: i32, value: f32) -> f32 {
        let n = self.row_count();
        let row = |value: f32| (value.max(0.) as usize).min(n);
        match op {
            query::ROW_TOP => self.row_top(row(value)) + self.pending_shift,
            query::ROW_HEIGHT if (value as usize) < n && value >= 0. => {
                self.heights.height(value as usize, self.estimate)
            }
            query::ROW_AT => self
                .heights
                .row_at((value - self.pending_shift - self.padding_top) as f64, self.estimate)
                .map_or(-1., |row| row as f32),
            query::ROW_MEASURED if value >= 0. => {
                self.heights.get(value as usize).map_or(0., |_| 1.)
            }
            query::ROW_COUNT => n as f32,
            query::FLYING => {
                (self.flight.is_some()
                    || matches!(self.request, Some(ScrollRequest::Row { smooth: true, .. }))
                    || matches!(self.request, Some(ScrollRequest::End { smooth: true })))
                    as i32 as f32
            }
            _ => 0.,
        }
    }

    /// The layout pass: instantiates and positions the rows around the viewport and writes the
    /// content geometry. `now` is the animation tick in milliseconds.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn layout(
        &mut self,
        ops: &mut impl RepeaterInstanceOps,
        layout_state: &mut RepeaterLayoutState,
        row_count: usize,
        props: &dyn ListViewProperties,
        anchored: &dyn AnchoredListViewProperties,
        listview_width: f32,
        listview_height: f32,
        now: u64,
    ) -> LayoutOutcome {
        let mut outcome = LayoutOutcome::default();
        let config = anchored.config();

        if self.row_count() != row_count {
            // A change that the notifications missed, or the first pass.
            self.heights.reset(row_count);
            outcome.geometry_changed = true;
            if let Some(Anchor::Row { row, .. }) = &mut self.anchor {
                *row = (*row).min(row_count.saturating_sub(1));
            }
        }
        self.stick_to_start = config.stick_to_start;
        self.config = Some(config.clone());
        self.content_y_driven = props.content_y_driven_by_binding();
        if row_count == 0 {
            ops.splice(0, ops.len(), 0);
            layout_state.offset = 0;
            self.kept_view_top = None;
            self.flight = None;
            self.request = None;
            self.viewport_height = listview_height;
            self.update_content_geometry(&config);
            props.content_height_set(LogicalLength::new(self.content_height as Coord));
            props.content_width_set(LogicalLength::new(listview_width as Coord));
            props.content_y_set(LogicalLength::default());
            self.written_content_y = Some(0.);
            self.written_end = self.max_view_top();
            outcome.geometry_changed |= core::mem::take(&mut self.pending_shift) != 0.;
            // `stick-to-end` stays as it is until there are rows to stick to.
            return outcome;
        }
        // Before the window has a size there is no viewport to fill;
        // the content geometry and the anchor stay.
        if listview_height <= 0. {
            ops.splice(0, ops.len(), 0);
            return outcome;
        }

        // This pass writes the `content-y` that the queries answered for until now.
        outcome.geometry_changed |= core::mem::take(&mut self.pending_shift) != 0.;

        // A new width changes the heights of the rows: the rows around the viewport are measured
        // again below, the others keep their heights for the old width as estimates.
        let old_padding_top = self.padding_top;
        let old_content_height = self.content_height;
        // Where the content ended on screen (the model changes since then are already in
        // `content_height`).
        let old_end = self.written_end;
        let first_pass = self.anchor.is_none();
        self.viewport_height = listview_height;
        self.update_content_geometry(&config);
        if let Some(view_top) = self.kept_view_top.take()
            && let Some(Anchor::Row { .. }) = self.anchor
        {
            self.anchor = Some(self.row_anchor_at(view_top));
        }

        // Something else set `stick-to-end`.
        let stick_to_end = anchored.stick_to_end();
        if self.seen_stick_to_end != Some(stick_to_end) {
            self.seen_stick_to_end = Some(stick_to_end);
            if !first_pass {
                self.flight = None;
                if stick_to_end {
                    self.anchor = Some(Anchor::End { offset: 0. });
                } else if let Some(Anchor::End { .. }) = self.anchor {
                    let view_top = -self.written_content_y.unwrap_or_default();
                    self.anchor = Some(self.row_anchor_at(view_top));
                }
            }
        }

        let content_y = props.content_y_get().get() as f32;
        let mut user_moved = false;
        match (self.anchor, self.written_content_y) {
            (None, _) => {
                self.anchor = Some(if stick_to_end {
                    Anchor::End { offset: 0. }
                } else {
                    self.row_anchor_at(-content_y)
                });
            }
            (Some(anchor), Some(written)) if (content_y - written).abs() > EPSILON => {
                // Something else moved the content: move the anchor along.
                // The rows inserted or resized since then are already in the anchor.
                user_moved = true;
                self.flight = None;
                let moved = written - content_y;
                self.anchor = Some(match anchor {
                    Anchor::End { offset } => Anchor::End { offset: offset + moved },
                    Anchor::Row { .. } => self.row_anchor_at(self.view_top_for(anchor) + moved),
                });
            }
            _ => {}
        }
        // With `stick-to-start`, a view at the start of the content stays there, whatever
        // changes before the first row (rows inserted there, the top padding).
        if config.stick_to_start
            && !user_moved
            && self.flight.is_none()
            && self.written_content_y.is_some_and(|y| y >= -EPSILON)
            && let Some(Anchor::Row { .. }) = self.anchor
        {
            self.anchor = Some(self.row_anchor_at(0.));
        }

        // Without a height to estimate the others by, measure the row at the anchor first.
        if self.heights.average().is_none() && config.estimated_row_height <= 0. {
            let row = match self.anchor {
                Some(Anchor::Row { row, .. }) => row,
                _ => row_count - 1,
            };
            self.measure(ops, layout_state, row, &mut outcome);
            self.update_content_geometry(&config);
        }

        self.start_requested_flight(ops, layout_state, row_count, &config, &mut outcome);

        // Content growing at the end while stuck to it: scroll to the new end smoothly, from
        // where the view was. The new rows are only measured below: the flight starts from the
        // estimated growth, and the measuring loop moves its start to keep the view in place.
        let mut growth_from = None;
        if !first_pass
            && !user_moved
            && self.appended
            && config.end_growth_duration > 0
            && self.flight.is_none()
            && let Some(Anchor::End { offset }) = self.anchor
        {
            let old_view_top = old_end + offset;
            let growth = self.max_view_top() - old_view_top;
            if growth > EPSILON {
                growth_from = Some(old_view_top);
                self.anchor = Some(Anchor::End { offset: -growth });
                self.flight = Some(Flight {
                    target: FlightTarget::End,
                    from: -growth,
                    start: None,
                    duration: config.end_growth_duration as u64,
                    easing: config.end_growth_easing,
                });
            }
        }
        self.appended = false;

        // Lay out the rows around the viewport until their heights settle. Each row gets the
        // `y` it keeps if the heights don't change, so that a pass that changes nothing sets
        // nothing (and bindings to the `y` of the rows aren't evaluated again).
        let extent = config.cache_extent.max(0.);
        let mut range = 0..0;
        for _ in 0..4 {
            if let Some(old_view_top) = growth_from {
                self.restart_end_growth(old_view_top);
            }
            self.advance_flight(now);
            let view_top = self.clamped_view_top(props);
            let first = self.row_at(view_top - extent);
            let last = self.row_at(view_top + listview_height + extent);
            let last = last.min(first + MAX_INSTANCES);
            range = first..last + 1;
            outcome.created |= set_instance_range(ops, layout_state, range.clone());
            let mut heights_changed = false;
            let mut y = (self.row_top(range.start) - view_top) as Coord;
            for (i, row) in range.clone().enumerate() {
                outcome.created |= ops.ensure_updated(i, row);
                heights_changed |= self.heights.set(row, lay_out_row(ops, i, &mut y));
            }
            if !heights_changed {
                break;
            }
            outcome.geometry_changed = true;
            self.update_content_geometry(&config);
        }
        if let Some(old_view_top) = growth_from {
            self.restart_end_growth(old_view_top);
        }

        // Position the rows relative to the viewport.
        self.advance_flight(now);
        let view_top = self.clamped_view_top(props);
        let mut content_width = listview_width;
        let mut y = (self.row_top(range.start) - view_top) as Coord;
        for i in 0..ops.len() {
            content_width = content_width.max(ops.listview_layout(i, &mut y) as f32);
        }

        if self.padding_top != old_padding_top || self.content_height != old_content_height {
            outcome.geometry_changed = true;
        }
        props.content_height_set(LogicalLength::new(self.content_height as Coord));
        props.content_width_set(LogicalLength::new(content_width as Coord));
        let new_content_y = -view_top;
        if (new_content_y - props.content_y_get_internal().get() as f32).abs() > EPSILON / 2. {
            // A flick's physics animation intercepts `set` and goes on from the new position.
            props.content_y_set(LogicalLength::new(new_content_y as Coord));
        }
        self.written_content_y = Some(new_content_y);
        self.written_end = self.max_view_top();

        // What stays in place from now on.
        let max_top = self.max_view_top();
        match self.anchor {
            _ if self.flight.is_some() => {}
            Some(Anchor::End { .. }) if user_moved => {
                let distance = max_top - view_top;
                self.anchor =
                    Some(if distance > config.stick_threshold.max(0.) || !config.can_stick {
                        self.row_anchor_at(view_top)
                    } else {
                        Anchor::End { offset: (-distance).min(0.) }
                    });
            }
            Some(Anchor::End { .. }) => {
                self.anchor = Some(Anchor::End { offset: view_top - max_top });
            }
            _ if user_moved && config.can_stick && view_top >= max_top - EPSILON => {
                self.anchor = Some(Anchor::End { offset: 0. });
            }
            _ => self.anchor = Some(self.row_anchor_at(view_top)),
        }
        self.sync_stick_to_end(anchored, &config);

        if self.flight.is_some() {
            // Keep the frames coming.
            crate::animations::animation_tick();
        }
        outcome
    }

    fn row_at(&self, y: f32) -> usize {
        self.heights.row_at((y - self.padding_top) as f64, self.estimate).unwrap_or_default()
    }

    /// The viewport's top edge from the anchor, in the content.
    /// While a physics animation (or a binding) drives `content-y`, it may overshoot (bounce).
    /// A two-way binding of `content-y` to another property doesn't drive it.
    fn clamped_view_top(&self, props: &dyn ListViewProperties) -> f32 {
        let view_top = self.view_top_for(self.anchor.unwrap_or(Anchor::End { offset: 0. }));
        if props.content_y_driven_by_binding() {
            view_top
        } else {
            view_top.clamp(0., self.max_view_top())
        }
    }

    fn sync_stick_to_end(
        &mut self,
        anchored: &dyn AnchoredListViewProperties,
        config: &AnchoredListViewConfig,
    ) {
        let stuck = match self.anchor {
            Some(Anchor::End { .. }) => {
                // A scroll to the end without `can-stick` ends at a row.
                config.can_stick
                    || self.flight.as_ref().is_some_and(|f| f.target == FlightTarget::End)
            }
            _ => false,
        };
        if self.seen_stick_to_end != Some(stuck) {
            self.seen_stick_to_end = Some(stuck);
            anchored.set_stick_to_end(stuck);
        }
    }

    /// Starts the flight of a `scroll-to-row` / `scroll-to-end`, or does it instantly.
    fn start_requested_flight(
        &mut self,
        ops: &mut impl RepeaterInstanceOps,
        layout_state: &mut RepeaterLayoutState,
        row_count: usize,
        config: &AnchoredListViewConfig,
        outcome: &mut LayoutOutcome,
    ) {
        let Some(request) = self.request.take() else { return };
        let view_top = match self.anchor {
            Some(anchor) => self.view_top_for(anchor).clamp(0., self.max_view_top()),
            None => 0.,
        };
        let max_distance = if config.scroll_jump_distance > 0. {
            config.scroll_jump_distance
        } else {
            self.viewport_height
        };
        let (target, smooth) = match request {
            ScrollRequest::Stop => {
                self.flight = None;
                self.anchor = Some(self.row_anchor_at(view_top));
                return;
            }
            ScrollRequest::End { smooth } => (FlightTarget::End, smooth),
            ScrollRequest::Row { row, align, offset, smooth } => {
                if row >= row_count {
                    return;
                }
                // Measure the target so that the alignment is right from the start.
                let height = self.measure(ops, layout_state, row, outcome);
                let align = if align == RowAlign::Nearest {
                    let top = self.row_top(row) + offset;
                    if top < view_top || height > self.viewport_height {
                        RowAlign::Top
                    } else if top + height > view_top + self.viewport_height {
                        RowAlign::Bottom
                    } else {
                        // Already fully visible.
                        self.flight = None;
                        return;
                    }
                } else {
                    align
                };
                (FlightTarget::Row { row, align, offset }, smooth)
            }
        };
        let target_view_top = self.target_view_top(target);
        let distance = view_top - target_view_top;
        if !smooth || config.scroll_duration <= 0 || distance.abs() <= EPSILON {
            self.flight = None;
            self.anchor = Some(self.target_anchor(target, 0.));
            return;
        }
        let (from, easing) = if distance.abs() > max_distance {
            (max_distance.copysign(distance), config.scroll_jump_easing)
        } else {
            (distance, config.scroll_easing)
        };
        self.flight = Some(Flight {
            target,
            from,
            start: None,
            duration: config.scroll_duration as u64,
            easing,
        });
        self.anchor = Some(self.target_anchor(target, from));
    }

    /// Instantiates `row` if needed and returns its height.
    fn measure(
        &mut self,
        ops: &mut impl RepeaterInstanceOps,
        layout_state: &mut RepeaterLayoutState,
        row: usize,
        outcome: &mut LayoutOutcome,
    ) -> f32 {
        let first = layout_state.offset;
        let end = first + ops.len();
        let index = if (first..end).contains(&row) {
            row - first
        } else if row == end {
            ops.splice(end - first, 0, 1);
            end - first
        } else if row + 1 == first {
            ops.splice(0, 0, 1);
            layout_state.offset = row;
            0
        } else {
            outcome.created |= set_instance_range(ops, layout_state, row..row + 1);
            0
        };
        outcome.created |= ops.ensure_updated(index, row);
        // Where the row is now, rather than at 0 and then back.
        let view_top = self.anchor.map_or(0., |anchor| self.view_top_for(anchor));
        let mut y = (self.row_top(row) - view_top) as Coord;
        let height = lay_out_row(ops, index, &mut y);
        if self.heights.set(row, height) {
            outcome.geometry_changed = true;
        }
        height
    }

    /// Moves the start of the flight of `end-growth-duration`, which starts in this pass, to
    /// keep the viewport's top edge at `old_view_top` with the heights measured so far.
    fn restart_end_growth(&mut self, old_view_top: f32) {
        let from = (old_view_top - self.max_view_top()).min(0.);
        match &mut self.flight {
            Some(flight) if flight.target == FlightTarget::End && from < -EPSILON => {
                flight.from = from;
                self.anchor = Some(Anchor::End { offset: from });
            }
            // No growth after all.
            Some(Flight { target: FlightTarget::End, .. }) => {
                self.flight = None;
                self.anchor = Some(Anchor::End { offset: 0. });
            }
            _ => {}
        }
    }

    /// The viewport's top edge that `target` asks for, with the current heights.
    fn target_view_top(&self, target: FlightTarget) -> f32 {
        self.view_top_for(self.target_anchor(target, 0.))
    }

    /// The anchor `distance` away from where `target` puts the viewport.
    fn target_anchor(&self, target: FlightTarget, distance: f32) -> Anchor {
        match target {
            FlightTarget::End => Anchor::End { offset: distance.min(0.) },
            FlightTarget::Row { row, align, offset } => {
                let height = self.heights.height(row, self.estimate);
                let position = align.row_position(height, self.viewport_height) + offset;
                Anchor::Row { row, offset: distance - position }
            }
        }
    }

    /// Moves the anchor along the flight, and ends the flight when it's done.
    fn advance_flight(&mut self, now: u64) {
        let Some(flight) = &mut self.flight else { return };
        let start = *flight.start.get_or_insert(now);
        let progress = if flight.duration == 0 {
            1.
        } else {
            (now.saturating_sub(start) as f32 / flight.duration as f32).min(1.)
        };
        let eased = crate::animations::easing_curve(&flight.easing, progress);
        let distance = flight.from * (1. - eased);
        let target = flight.target;
        if progress >= 1. {
            self.flight = None;
        }
        self.anchor = Some(self.target_anchor(target, distance));
    }
}

/// Sets the `y` of the instance `index` and advances `y` past it. Returns the row's height,
/// read from the row rather than as a difference of `y`s, which would round.
fn lay_out_row(ops: &mut impl RepeaterInstanceOps, index: usize, y: &mut Coord) -> f32 {
    let top = *y;
    ops.listview_layout(index, y);
    ops.height(index).unwrap_or(*y - top) as f32
}

/// Makes the instances cover exactly `range` of the rows, keeping the ones already there.
/// Returns whether the instances changed.
fn set_instance_range(
    ops: &mut impl RepeaterInstanceOps,
    layout_state: &mut RepeaterLayoutState,
    range: core::ops::Range<usize>,
) -> bool {
    let first = layout_state.offset;
    let end = first + ops.len();
    if range.start == first && range.end == end {
        return false;
    }
    if ops.len() == 0 || range.end <= first || range.start >= end {
        ops.splice(0, ops.len(), range.len());
    } else {
        if range.start < first {
            ops.splice(0, 0, first - range.start);
        } else if range.start > first {
            ops.splice(0, range.start - first, 0);
        }
        let (len, wanted) = (ops.len(), range.len());
        if wanted > len {
            ops.splice(len, 0, wanted - len);
        } else if wanted < len {
            ops.splice(wanted, len - wanted, 0);
        }
    }
    layout_state.offset = range.start;
    true
}

/// The anchored layout state of a repeater, see [`RepeaterInner::anchored`].
pub(super) struct AnchoredCell {
    /// Marked dirty when the geometry that the queries return changes.
    generation: Pin<Box<Property<()>>>,
    pub(super) state: RefCell<AnchoredState>,
    /// A model notification came in the middle of a layout pass.
    missed_notification: Cell<bool>,
    /// A query came in the middle of a layout pass, and got no answer.
    missed_query: Cell<bool>,
    /// A scroll requested in the middle of a layout pass (from the `init` of a row).
    pending_request: Cell<Option<ScrollRequest>>,
}

impl Default for AnchoredCell {
    fn default() -> Self {
        Self {
            generation: Box::pin(Property::new_named(
                (),
                "i_slint_core::AnchoredListView::generation",
            )),
            state: Default::default(),
            missed_notification: Cell::new(false),
            missed_query: Cell::new(false),
            pending_request: Cell::new(None),
        }
    }
}

impl Drop for AnchoredCell {
    fn drop(&mut self) {
        // The bindings that read the geometry must not keep the values of a dropped state.
        self.generation.mark_dirty();
    }
}

impl AnchoredCell {
    fn with_state(&self, f: impl FnOnce(&mut AnchoredState)) {
        match self.state.try_borrow_mut() {
            Ok(mut state) => f(&mut state),
            Err(_) => self.missed_notification.set(true),
        }
        self.generation.mark_dirty();
    }

    pub(super) fn row_added(&self, index: usize, count: usize) {
        self.with_state(|state| state.row_added(index, count));
    }

    pub(super) fn row_removed(&self, index: usize, count: usize) {
        self.with_state(|state| state.row_removed(index, count));
    }

    pub(super) fn reset(&self) {
        self.with_state(|state| state.reset());
    }
}

impl<C: RepeatedItemTree + 'static> Repeater<C> {
    fn anchored_cell(self: Pin<&Self>) -> Option<Rc<AnchoredCell>> {
        self.0.inner.try_borrow().ok()?.anchored.clone()
    }

    /// [`Self::ensure_updated_listview`] for an `AnchoredListView`.
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_updated_anchored_listview(
        self: Pin<&Self>,
        init: impl Fn() -> super::ItemTreeRc<C>,
        content_width: Option<Pin<&Property<LogicalLength>>>,
        content_height: Option<Pin<&Property<LogicalLength>>>,
        content_y: Pin<&Property<LogicalLength>>,
        listview_width: LogicalLength,
        listview_height: Pin<&Property<LogicalLength>>,
        anchored: &AnchoredListViewProps,
    ) -> bool {
        let props = TypedListViewProps { content_width, content_height, content_y };
        self.ensure_updated_anchored_listview_callback(
            init,
            &props,
            anchored,
            listview_width,
            listview_height.get(),
        )
    }

    /// Trait-based variant of [`Self::ensure_updated_anchored_listview`], for the interpreter.
    pub fn ensure_updated_anchored_listview_callback(
        self: Pin<&Self>,
        init: impl Fn() -> super::ItemTreeRc<C>,
        props: &dyn ListViewProperties,
        anchored: &dyn AnchoredListViewProperties,
        listview_width: LogicalLength,
        listview_height: LogicalLength,
    ) -> bool {
        let data = self.data();
        data.project_ref().is_dirty.set(false);
        let model = self.model();
        let row_count = model.row_count();
        let cell = data.inner.borrow_mut().anchored.get_or_insert_with(Default::default).clone();
        if cell.missed_notification.take() {
            cell.state.borrow_mut().heights.reset(0);
        }
        let mut layout_state = data.inner.borrow().layout_state.clone();
        let mut ops = RustRepeaterOps {
            inner: &data.inner,
            typed: &RepeaterTypedOps::<C> { init: &init, model: &model },
            instance_generation: data.project_ref().instance_generation,
        };
        let now = crate::animations::current_tick().as_millis();
        let outcome = cell.state.borrow_mut().layout(
            &mut ops,
            &mut layout_state,
            row_count,
            props,
            anchored,
            listview_width.get() as f32,
            listview_height.get() as f32,
            now,
        );
        data.inner.borrow_mut().layout_state = layout_state;
        // Another pass, in the same update, does a scroll that a row asked for during this one.
        let again = cell.pending_request.take().map(|request| {
            cell.state.borrow_mut().scroll(request);
            data.is_dirty.set(true);
        });
        if outcome.geometry_changed || cell.missed_query.take() {
            cell.generation.mark_dirty();
        }
        if outcome.created {
            data.instance_generation.mark_dirty();
        }
        ensure_children_instantiated(&self.0.inner) || outcome.created || again.is_some()
    }

    /// [`Self::track_changes_listview`] for an `AnchoredListView`.
    pub fn track_changes_anchored_listview(
        self: Pin<&Self>,
        content_width: Option<Pin<&Property<LogicalLength>>>,
        content_height: Option<Pin<&Property<LogicalLength>>>,
        content_y: Pin<&Property<LogicalLength>>,
        listview_width: LogicalLength,
        listview_height: Pin<&Property<LogicalLength>>,
        anchored: &AnchoredListViewProps,
    ) {
        self.track_changes_listview(
            content_width,
            content_height,
            content_y,
            listview_width,
            listview_height,
        );
        anchored.register_as_dependencies();
    }

    /// Implements the `anchored-geometry` function of the `AnchoredListView` widget:
    /// the geometry of the rows, in content coordinates. Registers a dependency on it.
    pub fn anchored_listview_query(self: Pin<&Self>, op: i32, value: f32) -> f32 {
        let Some(cell) = self.anchored_cell() else {
            // Not laid out yet: the first layout pass creates instances.
            self.track_instance_changes();
            return if op == query::ROW_AT { -1. } else { 0. };
        };
        cell.generation.as_ref().get();
        match cell.state.try_borrow() {
            Ok(state) => state.query(op, value),
            // In the middle of a layout pass, which then marks the generation dirty.
            Err(_) => {
                cell.missed_query.set(true);
                if op == query::ROW_AT { -1. } else { 0. }
            }
        }
    }

    /// Implements the `anchored-scroll` function of the `AnchoredListView` widget:
    /// `scroll-to-row`, `scroll-to-end` (row -1) and `stop-scrolling` (row -2).
    pub fn anchored_listview_scroll(
        self: Pin<&Self>,
        flickable_rc: &ItemRc,
        row: i32,
        align: i32,
        offset: LogicalLength,
        behavior: ScrollBehavior,
    ) {
        let smooth = behavior == ScrollBehavior::Smooth && !Flickable::reduced_motion(flickable_rc);
        let request = match row {
            scroll_target::END => ScrollRequest::End { smooth },
            scroll_target::STOP => ScrollRequest::Stop,
            row if row >= 0 => ScrollRequest::Row {
                row: row as usize,
                align: RowAlign::from_i32(align),
                offset: offset.get() as f32,
                smooth,
            },
            _ => return,
        };
        // Stop a flick, which would otherwise take over again.
        stop_flick(&flickable_rc.downgrade());
        // Before the first layout (from an `init`) the model wasn't read yet: reading it for the
        // first time replaces the repeater's state, the anchored one with this request in it.
        // Read it now, so that the request waits for the first layout.
        if self.data().inner.try_borrow().is_ok_and(|inner| inner.anchored.is_none()) {
            let _ = self.model();
        }
        let cell =
            self.data().inner.borrow_mut().anchored.get_or_insert_with(Default::default).clone();
        match cell.state.try_borrow_mut() {
            Ok(mut state) => state.scroll(request),
            // In the middle of a layout pass, which takes it at its end.
            Err(_) => cell.pending_request.set(Some(request)),
        }
        cell.generation.mark_dirty();
        self.data().is_dirty.set(true);
    }
}

/// Stops the flick inertia of the Flickable, leaving the content where it is.
fn stop_flick(flickable: &ItemWeak) {
    let Some(flickable_rc) = flickable.upgrade() else { return };
    let Some(flickable) = flickable_rc.downcast::<Flickable>() else { return };
    let flickable = flickable.as_pin_ref();
    flickable.scroll_to(
        &flickable_rc,
        crate::api::LogicalPosition::new(
            -flickable.content_x().get() as f32,
            -flickable.content_y().get() as f32,
        ),
        ScrollBehavior::Instant,
    );
}

/// Lets the repeater code reach the state without naming the types.
impl RepeaterInner {
    pub(super) fn anchored_row_added(&self, index: usize, count: usize) {
        if let Some(cell) = &self.anchored {
            cell.row_added(index, count);
        }
    }
    pub(super) fn anchored_row_removed(&self, index: usize, count: usize) {
        if let Some(cell) = &self.anchored {
            cell.row_removed(index, count);
        }
    }
    pub(super) fn anchored_reset(&self) {
        if let Some(cell) = &self.anchored {
            cell.reset();
        }
    }
}

#[cfg(test)]
mod tests;
