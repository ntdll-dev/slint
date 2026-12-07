// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tests of the `AnchoredListView` layout on rows of given heights, without a window.

use super::*;
use alloc::vec;
use std::collections::BTreeMap;

/// Instances of rows whose heights the test sets.
#[derive(Default)]
struct FakeOps {
    /// The heights of the rows of the model.
    heights: Vec<f32>,
    /// The row of each instance, `None` until it's updated.
    instances: Vec<Option<usize>>,
    /// The `y` that the last `listview_layout` gave each row.
    positions: RefCell<BTreeMap<usize, f32>>,
    /// How many times `listview_layout` gave a row another `y` than the last time.
    moves: Cell<usize>,
    created: usize,
}

impl RepeaterInstanceOps for FakeOps {
    fn len(&self) -> usize {
        self.instances.len()
    }
    fn splice(&mut self, position: usize, remove: usize, add: usize) {
        self.instances
            .splice(position..position + remove, core::iter::repeat_n(None, add))
            .for_each(drop);
    }
    fn ensure_updated(&mut self, instance_idx: usize, row: usize) -> bool {
        let created = self.instances[instance_idx].is_none();
        self.created += created as usize;
        self.instances[instance_idx] = Some(row);
        created
    }
    fn height(&self, instance_idx: usize) -> Option<Coord> {
        self.instances[instance_idx].map(|row| self.heights[row] as Coord)
    }
    fn listview_layout(&self, instance_idx: usize, y: &mut Coord) -> Coord {
        let row = self.instances[instance_idx].unwrap();
        if self.positions.borrow_mut().insert(row, *y as f32) != Some(*y as f32) {
            self.moves.set(self.moves.get() + 1);
        }
        *y += self.heights[row] as Coord;
        100 as Coord
    }
}

#[derive(Default)]
struct FakeListViewProps {
    content_y: Cell<f32>,
    content_height: Cell<f32>,
    content_width: Cell<f32>,
}

impl ListViewProperties for FakeListViewProps {
    fn content_y_get(&self) -> LogicalLength {
        LogicalLength::new(self.content_y.get() as Coord)
    }
    fn content_y_get_internal(&self) -> LogicalLength {
        self.content_y_get()
    }
    fn content_y_set(&self, value: LogicalLength) {
        self.content_y.set(value.get() as f32)
    }
    fn content_y_has_binding(&self) -> bool {
        false
    }
    fn computes_content_height(&self) -> bool {
        true
    }
    fn content_width_set(&self, value: LogicalLength) {
        self.content_width.set(value.get() as f32)
    }
    fn content_height_set(&self, value: LogicalLength) {
        self.content_height.set(value.get() as f32)
    }
    fn register_as_dependencies(&self) {}
}

struct FakeAnchoredProps {
    stick_to_end: Cell<bool>,
    config: RefCell<AnchoredListViewConfig>,
}

impl AnchoredListViewProperties for FakeAnchoredProps {
    fn stick_to_end(&self) -> bool {
        self.stick_to_end.get()
    }
    fn set_stick_to_end(&self, value: bool) {
        self.stick_to_end.set(value)
    }
    fn config(&self) -> AnchoredListViewConfig {
        self.config.borrow().clone()
    }
}

const VIEWPORT: f32 = 500.;
const FRAME_MS: u64 = 16;

struct Harness {
    ops: FakeOps,
    layout_state: RepeaterLayoutState,
    state: AnchoredState,
    props: FakeListViewProps,
    anchored: FakeAnchoredProps,
    width: f32,
    height: f32,
    now: u64,
}

impl Harness {
    fn new(heights: Vec<f32>, stick_to_end: bool) -> Self {
        Self::with_estimate(heights, stick_to_end, 0.)
    }

    /// With `estimated-row-height`: the unmeasured rows count as `estimate`, not as the average,
    /// so that measuring rows doesn't move `content-y`.
    fn with_estimate(heights: Vec<f32>, stick_to_end: bool, estimate: f32) -> Self {
        let mut harness = Self {
            ops: FakeOps { heights, ..Default::default() },
            layout_state: RepeaterLayoutState::default(),
            state: AnchoredState::default(),
            props: FakeListViewProps::default(),
            anchored: FakeAnchoredProps {
                stick_to_end: Cell::new(stick_to_end),
                config: RefCell::new(AnchoredListViewConfig {
                    can_stick: true,
                    stick_threshold: 24.,
                    align_to_end: true,
                    cache_extent: 100.,
                    estimated_row_height: estimate,
                    scroll_duration: 240,
                    ..Default::default()
                }),
            },
            width: 300.,
            height: VIEWPORT,
            now: 1000,
        };
        harness.pass();
        harness
    }

    fn pass(&mut self) -> LayoutOutcome {
        let row_count = self.ops.heights.len();
        self.state.layout(
            &mut self.ops,
            &mut self.layout_state,
            row_count,
            &self.props,
            &self.anchored,
            self.width,
            self.height,
            self.now,
        )
    }

    fn frame(&mut self) {
        self.now += FRAME_MS;
        self.pass();
    }

    /// Runs frames until no flight is left.
    fn settle(&mut self) -> Vec<f32> {
        let mut positions = vec![self.content_y()];
        for _ in 0..200 {
            if self.state.query(query::FLYING, 0.) == 0. {
                return positions;
            }
            self.frame();
            positions.push(self.content_y());
        }
        panic!("the flight didn't end: {positions:?}");
    }

    /// Forgets the instances, as the repeater makes them dirty when rows move.
    fn drop_instances(&mut self) {
        self.ops.instances.clear();
        self.layout_state.offset = 0;
    }

    fn insert(&mut self, index: usize, heights: &[f32]) {
        self.ops.heights.splice(index..index, heights.iter().copied());
        self.state.row_added(index, heights.len());
        self.drop_instances();
    }

    fn remove(&mut self, index: usize, count: usize) {
        self.ops.heights.drain(index..index + count);
        self.state.row_removed(index, count);
        self.drop_instances();
    }

    fn set_height(&mut self, row: usize, height: f32) {
        self.ops.heights[row] = height;
    }

    fn config(&self) -> std::cell::RefMut<'_, AnchoredListViewConfig> {
        self.anchored.config.borrow_mut()
    }

    fn content_y(&self) -> f32 {
        self.props.content_y.get()
    }

    fn content_height(&self) -> f32 {
        self.props.content_height.get()
    }

    /// Scrolls like a drag would: the content moves up by `distance`.
    fn user_scroll(&mut self, distance: f32) {
        self.props.content_y.set(self.content_y() - distance);
    }

    fn stuck(&self) -> bool {
        self.anchored.stick_to_end.get()
    }

    fn instantiated(&self) -> core::ops::Range<usize> {
        self.layout_state.offset..self.layout_state.offset + self.ops.instances.len()
    }

    /// The `y` of `row` in the viewport, if it has an instance.
    fn y_of(&self, row: usize) -> Option<f32> {
        self.instantiated().contains(&row).then(|| self.ops.positions.borrow()[&row])
    }

    /// The rows that are at least partly in the viewport.
    fn visible_rows(&self) -> Vec<usize> {
        self.instantiated()
            .filter(|row| {
                let y = self.ops.positions.borrow()[row];
                y + self.ops.heights[*row] > 0. && y < self.height
            })
            .collect()
    }

    fn assert_contiguous(&self) {
        let rows = self.instantiated().collect::<Vec<_>>();
        for pair in rows.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            assert_close(
                self.ops.positions.borrow()[&a] + self.ops.heights[a],
                self.ops.positions.borrow()[&b],
            );
        }
    }
}

#[track_caller]
fn assert_close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.01, "expected {expected}, got {actual}");
}

fn rows(count: usize, height: f32) -> Vec<f32> {
    vec![height; count]
}

/// Heights from 30 to 90 in a pattern.
fn varied_rows(count: usize) -> Vec<f32> {
    (0..count).map(|i| 30. + ((i * 7) % 13) as f32 * 5.).collect()
}

/// A small deterministic generator.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

#[test]
fn height_cache_matches_naive_sums() {
    let mut random = Lcg(7);
    let mut cache = HeightCache::default();
    let mut naive: Vec<Option<f32>> = Vec::new();
    for round in 0..60 {
        match random.next() % 4 {
            0 => {
                let index = (random.next() as usize) % (naive.len() + 1);
                let count = (random.next() % 20) as usize;
                cache.splice(index, 0, count);
                naive.splice(index..index, core::iter::repeat_n(None, count));
            }
            1 if !naive.is_empty() => {
                let index = (random.next() as usize) % naive.len();
                let count = ((random.next() % 5) as usize).min(naive.len() - index);
                cache.splice(index, count, 0);
                naive.drain(index..index + count);
            }
            _ => {
                for _ in 0..10 {
                    if naive.is_empty() {
                        break;
                    }
                    let row = (random.next() as usize) % naive.len();
                    let height = (random.next() % 100) as f32;
                    cache.set(row, height);
                    naive[row] = Some(height);
                }
            }
        }
        let estimate = 10. + round as f32;
        let height = |h: &Option<f32>| h.unwrap_or(estimate) as f64;
        let mut top = 0f64;
        for (row, h) in naive.iter().enumerate() {
            assert!((cache.top(row, estimate) - top).abs() < 1e-6, "top of {row}");
            assert_eq!(cache.get(row), *h);
            // The middle of a row with a height is in it.
            if height(h) > 0. {
                assert_eq!(cache.row_at(top + height(h) / 2., estimate), Some(row));
            }
            top += height(h);
        }
        assert!((cache.total(estimate) - top).abs() < 1e-6);
        assert_eq!(cache.row_at(-5., estimate), (!naive.is_empty()).then_some(0));
        assert_eq!(cache.row_at(top + 5., estimate), naive.len().checked_sub(1));
    }
}

#[test]
fn starts_at_the_end_when_stuck() {
    let h = Harness::new(rows(100, 50.), true);
    assert_close(h.content_height(), 5000.);
    assert_close(h.content_y(), -4500.);
    assert_close(h.y_of(99).unwrap(), 450.);
    assert!(h.stuck());
    h.assert_contiguous();
    // Only the rows around the viewport exist.
    assert!(h.instantiated().len() <= 10 + 2 * 2 + 2, "{:?}", h.instantiated());
}

#[test]
fn starts_at_the_top_when_not_stuck() {
    let h = Harness::new(rows(100, 50.), false);
    assert_close(h.content_y(), 0.);
    assert_close(h.y_of(0).unwrap(), 0.);
    assert!(!h.stuck());
}

#[test]
fn short_content_sits_at_the_end() {
    let mut h = Harness::new(rows(3, 50.), true);
    assert_close(h.content_height(), VIEWPORT);
    assert_close(h.y_of(0).unwrap(), 350.);
    assert_close(h.state.query(query::ROW_TOP, 0.), 350.);
    assert_close(h.content_y(), 0.);

    h.config().align_to_end = false;
    h.pass();
    assert_close(h.content_height(), 150.);
    assert_close(h.y_of(0).unwrap(), 0.);
}

#[test]
fn paddings_are_in_the_content() {
    let mut h = Harness::new(rows(100, 50.), true);
    h.config().padding_top = 20.;
    h.config().padding_bottom = 8.;
    h.pass();
    assert_close(h.content_height(), 5028.);
    assert_close(h.y_of(99).unwrap(), VIEWPORT - 8. - 50.);
    assert_close(h.state.query(query::ROW_TOP, 1.), 70.);
}

/// A history scrolled to row 50 of 100 rows of 50 px.
fn scrolled_to_middle() -> Harness {
    let mut h = Harness::with_estimate(rows(100, 50.), false, 50.);
    h.user_scroll(2500.);
    h.pass();
    assert_close(h.content_y(), -2500.);
    assert_close(h.y_of(50).unwrap(), 0.);
    assert!(!h.stuck());
    h
}

#[test]
fn rows_inserted_above_keep_the_visible_rows_in_place() {
    let mut h = scrolled_to_middle();
    h.insert(0, &[30.; 10]);
    h.pass();
    assert_close(h.y_of(60).unwrap(), 0.);
    // The new rows aren't measured yet: they count as the estimate.
    assert_close(h.content_y(), -3000.);
    assert_close(h.content_height(), 5500.);
    h.assert_contiguous();
    // Measuring them (scrolling up to them) doesn't move the rows in view either.
    h.user_scroll(-2550.);
    h.pass();
    assert_close(h.y_of(9).unwrap(), 0.);
    h.assert_contiguous();
    h.user_scroll(-1000.);
    h.pass();
    assert_close(h.content_y(), 0.);
    assert_close(h.content_height(), 5300.);
}

#[test]
fn rows_inserted_at_the_anchor_row_keep_the_visible_rows_in_place() {
    let mut h = scrolled_to_middle();
    h.insert(50, &[40., 40.]);
    h.pass();
    assert_close(h.y_of(52).unwrap(), 0.);
    assert_close(h.content_y(), -2580.);
}

#[test]
fn rows_inserted_below_dont_move_anything() {
    let mut h = scrolled_to_middle();
    h.insert(80, &[40.; 5]);
    h.pass();
    assert_close(h.content_y(), -2500.);
    assert_close(h.y_of(50).unwrap(), 0.);
}

#[test]
fn rows_removed_above_keep_the_visible_rows_in_place() {
    let mut h = scrolled_to_middle();
    h.remove(10, 5);
    h.pass();
    assert_close(h.y_of(45).unwrap(), 0.);
    assert_close(h.content_y(), -2250.);
}

#[test]
fn a_row_growing_above_keeps_the_visible_rows_in_place() {
    let mut h = scrolled_to_middle();
    // Row 49 is above the viewport, within the cache extent.
    assert!(h.instantiated().contains(&49));
    h.set_height(49, 80.);
    h.pass();
    assert_close(h.y_of(50).unwrap(), 0.);
    assert_close(h.content_y(), -2530.);
}

#[test]
fn a_row_growing_below_doesnt_move_anything() {
    let mut h = scrolled_to_middle();
    h.set_height(52, 80.);
    h.pass();
    assert_close(h.content_y(), -2500.);
    assert_close(h.y_of(53).unwrap(), 180.);
}

#[test]
fn unmeasured_rows_above_become_exact_without_moving_the_view() {
    // Rows of varied heights: the estimate for the rows above the viewport is off.
    let heights = varied_rows(400);
    let mut h = Harness::new(heights.clone(), true);
    let bottom_row = 399;
    assert_close(h.y_of(bottom_row).unwrap() + heights[bottom_row], VIEWPORT);
    // Scroll up through the whole history: the visible rows never jump.
    for _ in 0..1000 {
        let before: Vec<(usize, f32)> =
            h.visible_rows().into_iter().map(|row| (row, h.y_of(row).unwrap())).collect();
        let step = h.content_y().abs().min(60.);
        h.user_scroll(-step);
        h.pass();
        for (row, y) in before {
            if let Some(after) = h.y_of(row) {
                assert_close(after, y + step);
            }
        }
        h.assert_contiguous();
        if h.content_y() >= 0. {
            break;
        }
    }
    assert_close(h.content_y(), 0.);
    // All rows are measured now: the content height is exact.
    assert_close(h.content_height(), heights.iter().sum());
}

#[test]
fn stuck_view_follows_rows_added_at_the_end() {
    let mut h = Harness::with_estimate(rows(100, 50.), true, 50.);
    h.insert(100, &[50., 60., 70.]);
    h.pass();
    assert_close(h.y_of(102).unwrap(), VIEWPORT - 70.);
    assert_close(h.content_y(), -(5180. - VIEWPORT));
    assert!(h.stuck());
}

#[test]
fn stuck_view_follows_the_last_row_growing() {
    let mut h = Harness::new(rows(100, 50.), true);
    h.set_height(99, 120.);
    h.pass();
    assert_close(h.y_of(99).unwrap(), VIEWPORT - 120.);
}

#[test]
fn scrolling_away_unsticks_and_back_sticks() {
    let mut h = Harness::new(rows(100, 50.), true);
    // Within the threshold, it stays stuck.
    h.user_scroll(-10.);
    h.pass();
    assert!(h.stuck());
    h.user_scroll(-100.);
    h.pass();
    assert!(!h.stuck());
    let content_y = h.content_y();
    h.insert(100, &[50.]);
    h.pass();
    assert_close(h.content_y(), content_y);
    // Back to the end.
    h.user_scroll(h.content_height() - VIEWPORT + h.content_y());
    h.pass();
    assert!(h.stuck());
    h.insert(101, &[50.]);
    h.pass();
    assert_close(h.content_y(), -(h.content_height() - VIEWPORT));
}

#[test]
fn reaching_the_end_doesnt_stick_without_can_stick() {
    let mut h = scrolled_to_middle();
    h.config().can_stick = false;
    h.user_scroll(2000.);
    h.pass();
    assert!(!h.stuck());
    h.insert(100, &[50.]);
    h.pass();
    assert_close(h.content_y(), -4500.);
}

#[test]
fn setting_stick_to_end_scrolls_to_the_end() {
    let mut h = scrolled_to_middle();
    h.anchored.stick_to_end.set(true);
    h.pass();
    assert_close(h.content_y(), -4500.);
    // And unsetting it keeps the place.
    h.anchored.stick_to_end.set(false);
    h.pass();
    h.insert(100, &[50.]);
    h.pass();
    assert_close(h.content_y(), -4500.);
}

#[test]
fn a_scroll_while_rows_are_inserted_above_moves_relative_to_the_rows() {
    // As in a flick: the physics move `content-y` from what the last pass wrote, and rows came
    // in above in the same frame.
    let mut h = scrolled_to_middle();
    h.user_scroll(30.);
    h.insert(0, &[40.; 5]);
    h.pass();
    // The new rows count as the estimate until they're measured.
    assert_close(h.content_y(), -(2500. + 30. + 250.));
    assert_close(h.y_of(55).unwrap(), -30.);
}

#[test]
fn a_new_width_measures_the_rows_again_and_keeps_the_anchor() {
    let mut h = scrolled_to_middle();
    for height in h.ops.heights.iter_mut() {
        *height = 100.;
    }
    h.width = 150.;
    h.pass();
    assert_close(h.y_of(50).unwrap(), 0.);
    h.assert_contiguous();

    let mut h = Harness::new(rows(100, 50.), true);
    for height in h.ops.heights.iter_mut() {
        *height = 100.;
    }
    h.width = 150.;
    h.pass();
    assert_close(h.y_of(99).unwrap(), VIEWPORT - 100.);
}

#[test]
fn a_model_reset_starts_over_from_stick_to_end() {
    let mut h = scrolled_to_middle();
    h.anchored.stick_to_end.set(true);
    h.config().estimated_row_height = 40.;
    h.ops.heights = rows(20, 40.);
    h.state.reset();
    h.drop_instances();
    h.pass();
    assert_close(h.content_y(), -(800. - VIEWPORT));
}

#[test]
fn queries_match_the_layout() {
    let h = Harness::new(varied_rows(200), true);
    for row in h.visible_rows() {
        assert_close(
            h.state.query(query::ROW_TOP, row as f32) + h.content_y(),
            h.y_of(row).unwrap(),
        );
        assert_close(h.state.query(query::ROW_HEIGHT, row as f32), h.ops.heights[row]);
        assert_eq!(h.state.query(query::ROW_MEASURED, row as f32), 1.);
        let middle = h.state.query(query::ROW_TOP, row as f32) + h.ops.heights[row] / 2.;
        assert_eq!(h.state.query(query::ROW_AT, middle), row as f32);
    }
    assert_eq!(h.state.query(query::ROW_MEASURED, 0.), 0.);
    assert_eq!(h.state.query(query::ROW_COUNT, 0.), 200.);
    assert_close(h.state.query(query::ROW_TOP, 200.), h.content_height());
}

fn request_row(h: &mut Harness, row: usize, align: RowAlign, offset: f32, smooth: bool) {
    h.state.scroll(ScrollRequest::Row { row, align, offset, smooth });
    h.pass();
}

#[test]
fn instant_scroll_to_row() {
    let mut h = Harness::new(varied_rows(400), true);
    request_row(&mut h, 100, RowAlign::Top, 0., false);
    assert_close(h.y_of(100).unwrap(), 0.);
    assert!(!h.stuck());
    request_row(&mut h, 200, RowAlign::Center, 0., false);
    assert_close(h.y_of(200).unwrap(), (VIEWPORT - h.ops.heights[200]) / 2.);
    request_row(&mut h, 250, RowAlign::Bottom, -10., false);
    assert_close(h.y_of(250).unwrap(), VIEWPORT - h.ops.heights[250] - 10.);
    // Restoring a saved place: the row 20 px above the viewport's top edge.
    request_row(&mut h, 150, RowAlign::Top, -20., false);
    assert_close(h.y_of(150).unwrap(), -20.);
    // A row that is fully visible doesn't move with `nearest`.
    let content_y = h.content_y();
    let visible = h.visible_rows()[2];
    request_row(&mut h, visible, RowAlign::Nearest, 0., false);
    assert_close(h.content_y(), content_y);
    // One below goes to the bottom.
    request_row(&mut h, 300, RowAlign::Nearest, 0., false);
    assert_close(h.y_of(300).unwrap(), VIEWPORT - h.ops.heights[300]);
}

#[test]
fn smooth_scroll_lands_exactly_on_a_row_with_unmeasured_rows_on_the_way() {
    let mut h = Harness::new(varied_rows(400), true);
    let target = 250;
    let expected = (VIEWPORT - h.ops.heights[target]) / 2.;
    // Where the target is in the viewport, from its estimated top until it's measured:
    // `content-y` itself moves whenever rows above get measured.
    let target_y = |h: &Harness| h.state.query(query::ROW_TOP, target as f32) + h.content_y();
    request_row(&mut h, target, RowAlign::Center, 0., true);
    let mut positions = vec![target_y(&h)];
    while h.state.query(query::FLYING, 0.) != 0. {
        assert!(positions.len() < 100, "{positions:?}");
        h.frame();
        positions.push(target_y(&h));
    }
    assert_close(h.y_of(target).unwrap(), expected);
    // A far target jumps first, to the jump distance (the viewport height) from where it ends up.
    assert!((positions[0] - expected).abs() <= VIEWPORT + 0.01, "{positions:?}");
    // The flight moves monotonically and takes the scroll duration.
    let steps = positions.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>();
    assert!(steps.iter().all(|s| *s >= -0.01), "{steps:?}");
    assert!(positions.len() as u64 * FRAME_MS >= 240, "{positions:?}");
    assert!(!h.stuck());
}

#[test]
fn smooth_scroll_to_a_near_row_doesnt_jump() {
    let mut h = Harness::new(rows(100, 50.), true);
    request_row(&mut h, 85, RowAlign::Top, 0., true);
    let positions = h.settle();
    let steps = positions.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>();
    assert!(steps.iter().all(|s| s.abs() < 100.), "{steps:?}");
    assert_close(h.y_of(85).unwrap(), 0.);
    // A row that can't get to the top stops at the end.
    request_row(&mut h, 95, RowAlign::Top, 0., true);
    h.settle();
    assert_close(h.y_of(95).unwrap(), 250.);
}

#[test]
fn a_user_scroll_stops_a_flight() {
    let mut h = Harness::new(rows(100, 50.), true);
    request_row(&mut h, 80, RowAlign::Top, 0., true);
    h.frame();
    h.user_scroll(5.);
    h.frame();
    assert_eq!(h.state.query(query::FLYING, 0.), 0.);
    let content_y = h.content_y();
    h.frame();
    assert_close(h.content_y(), content_y);
}

#[test]
fn smooth_scroll_to_the_end_follows_rows_added_on_the_way() {
    let mut h = scrolled_to_middle();
    h.state.scroll(ScrollRequest::End { smooth: true });
    h.pass();
    h.frame();
    h.insert(100, &[50., 50.]);
    h.settle();
    assert_close(h.content_y(), -(5100. - VIEWPORT));
    assert!(h.stuck());
    // And then stays at the end.
    h.insert(102, &[50.]);
    h.pass();
    assert_close(h.content_y(), -(5150. - VIEWPORT));
}

#[test]
fn rows_added_at_the_end_slide_in_with_end_growth_duration() {
    let mut h = Harness::new(rows(100, 50.), true);
    h.config().end_growth_duration = 150;
    h.insert(100, &[50.]);
    h.pass();
    // Starts where it was.
    assert_close(h.content_y(), -4500.);
    let positions = h.settle();
    assert_close(h.content_y(), -4550.);
    assert!(positions.len() >= 150 / FRAME_MS as usize, "{positions:?}");
    assert!(h.stuck());
}

#[test]
fn stop_scrolling_keeps_the_place() {
    let mut h = Harness::new(rows(100, 50.), true);
    request_row(&mut h, 10, RowAlign::Top, 0., true);
    h.frame();
    h.frame();
    h.state.scroll(ScrollRequest::Stop);
    h.pass();
    let content_y = h.content_y();
    h.frame();
    assert_close(h.content_y(), content_y);
    assert_eq!(h.state.query(query::FLYING, 0.), 0.);
}

#[test]
fn an_empty_model_keeps_stick_to_end() {
    let mut h = Harness::new(Vec::new(), true);
    assert!(h.stuck());
    assert_close(h.content_height(), VIEWPORT);
    h.insert(0, &[50.; 20]);
    h.pass();
    assert_close(h.content_y(), -(1000. - VIEWPORT));
}

#[test]
fn a_pass_that_changes_nothing_doesnt_move_the_rows() {
    let mut h = Harness::new(varied_rows(200), true);
    h.pass();
    h.ops.moves.set(0);
    h.pass();
    assert_eq!(h.ops.moves.get(), 0);

    // A row growing below the top of the viewport moves only the rows after it, once each.
    let mut h = Harness::new(varied_rows(200), false);
    h.user_scroll(2000.);
    h.pass();
    h.pass();
    let rows = h.instantiated();
    let grown = rows.start + rows.len() / 2;
    h.set_height(grown, h.ops.heights[grown] + 40.);
    h.ops.moves.set(0);
    h.pass();
    assert_eq!(h.instantiated().start, rows.start);
    assert_eq!(h.ops.moves.get(), h.instantiated().end - grown - 1);
    h.assert_contiguous();
}

#[test]
fn rows_added_at_the_end_slide_in_from_where_the_view_was_whatever_the_estimate() {
    // Unmeasured rows count as 50; the new row is 86 high.
    let mut h = Harness::with_estimate(rows(100, 50.), true, 50.);
    h.config().end_growth_duration = 150;
    h.insert(100, &[86.]);
    h.pass();
    // The first frame shows what was shown before, not 36 px (86 - 50) further.
    assert_close(h.content_y(), -4500.);
    let positions = h.settle();
    assert_close(h.content_y(), -(5086. - VIEWPORT));
    assert!(positions.windows(2).all(|pair| pair[1] <= pair[0] + 0.01), "{positions:?}");
    assert!(h.stuck());

    // A new row lower than the estimate.
    h.insert(101, &[20.]);
    h.pass();
    assert_close(h.content_y(), -(5086. - VIEWPORT));
    h.settle();
    assert_close(h.content_y(), -(5106. - VIEWPORT));
}

/// `content-y` as the generated code passes it: a property, here linked with `<=>` to another.
fn two_way_linked_content_y(
    other_binding: bool,
) -> (Pin<Box<Property<LogicalLength>>>, Pin<Box<Property<LogicalLength>>>) {
    let content_y = Box::pin(Property::new(LogicalLength::default()));
    let other = Box::pin(Property::new(LogicalLength::default()));
    Property::link_two_way(content_y.as_ref(), other.as_ref());
    if other_binding {
        other.as_ref().set_binding(|| LogicalLength::new(100 as Coord));
    }
    (content_y, other)
}

#[test]
fn a_two_way_binding_of_content_y_doesnt_turn_off_the_bounds() {
    let (content_y, other) = two_way_linked_content_y(false);
    assert!(content_y.has_binding());
    let props = TypedListViewProps {
        content_width: None,
        content_height: None,
        content_y: content_y.as_ref(),
    };
    assert!(!props.content_y_driven_by_binding());

    let mut ops = FakeOps { heights: rows(100, 50.), ..Default::default() };
    let mut layout_state = RepeaterLayoutState::default();
    let mut state = AnchoredState::default();
    let anchored = FakeAnchoredProps {
        stick_to_end: Cell::new(true),
        config: RefCell::new(AnchoredListViewConfig {
            can_stick: true,
            stick_threshold: 24.,
            cache_extent: 100.,
            ..Default::default()
        }),
    };
    let mut pass = |ops: &mut FakeOps| {
        state.layout(ops, &mut layout_state, 100, &props, &anchored, 300., VIEWPORT, 1000)
    };
    pass(&mut ops);
    // At the end.
    assert_close(other.as_ref().get().get() as f32, -(5000. - VIEWPORT));
    // Scrolled past the start through the other property: back at the start.
    other.as_ref().set(LogicalLength::new(300 as Coord));
    pass(&mut ops);
    assert_close(other.as_ref().get().get() as f32, 0.);
    assert_close(ops.positions.borrow()[&0], 0.);
    // And past the end.
    other.as_ref().set(LogicalLength::new(-6000 as Coord));
    pass(&mut ops);
    assert_close(content_y.as_ref().get().get() as f32, -(5000. - VIEWPORT));

    // A binding (or an animation) on the other side drives `content-y`.
    let (content_y, _other) = two_way_linked_content_y(true);
    let props = TypedListViewProps {
        content_width: None,
        content_height: None,
        content_y: content_y.as_ref(),
    };
    assert!(props.content_y_driven_by_binding());
}

#[test]
fn a_row_requested_before_the_first_pass_ends_at_the_top() {
    // A list created with its rows (and a `content-y` left by a previous one) that asks for a row
    // in its `init`, while stuck to the end: nothing is measured yet.
    for (target, heights) in [
        (30, (0..50).map(|i| 40. + ((i * 7) % 4) as f32 * 30.).collect::<Vec<f32>>()),
        (30, (0..50).map(|i| if i < 30 { 40. } else { 140. }).collect()),
        (30, (0..50).map(|i| if i < 30 { 140. } else { 40. }).collect()),
        (40, (0..50).map(|i| if i == 49 { 300. } else { 50. }).collect()),
    ] {
        let mut h = Harness::with_estimate(Vec::new(), true, 0.);
        h.config().cache_extent = VIEWPORT;
        h.ops.heights = heights;
        h.state.reset();
        h.drop_instances();
        h.props.content_y.set(-19719.);
        h.state.scroll(ScrollRequest::Row {
            row: target,
            align: RowAlign::Top,
            offset: 0.,
            smooth: false,
        });
        h.pass();
        for _ in 0..3 {
            h.frame();
        }
        assert_close(h.y_of(target).unwrap(), 0.);
        assert!(!h.stuck());
    }
}

/// A chat list: 100 rows of 50 px, sorted newest first, `stick-to-start`.
fn chat_list() -> Harness {
    let mut h = Harness::with_estimate(rows(100, 50.), false, 50.);
    h.config().can_stick = false;
    h.config().align_to_end = false;
    h.config().stick_to_start = true;
    h.pass();
    assert_close(h.content_y(), 0.);
    h
}

/// A chat with a new message moves from `from` to `to`: the model removes it and inserts it.
fn move_row(h: &mut Harness, from: usize, to: usize) {
    let height = h.ops.heights[from];
    h.remove(from, 1);
    h.insert(to, &[height]);
}

#[test]
fn stick_to_start_shows_rows_inserted_at_the_start() {
    let mut h = chat_list();
    move_row(&mut h, 30, 0);
    h.pass();
    assert_close(h.content_y(), 0.);
    assert_close(h.y_of(0).unwrap(), 0.);
    assert_close(h.y_of(1).unwrap(), 50.);
    h.insert(0, &[50.]);
    h.pass();
    assert_close(h.content_y(), 0.);
    assert_close(h.y_of(2).unwrap(), 100.);

    // With a padding above the rows too.
    h.config().padding_top = 8.;
    h.pass();
    h.insert(0, &[50.]);
    h.pass();
    assert_close(h.content_y(), 0.);
    assert_close(h.y_of(0).unwrap(), 8.);

    // Without `stick-to-start`, the rows in view stay where they are.
    h.config().stick_to_start = false;
    h.pass();
    h.insert(0, &[50.]);
    h.pass();
    assert_close(h.content_y(), -50.);
    assert_close(h.y_of(1).unwrap(), 8.);
}

#[test]
fn stick_to_start_keeps_the_visible_rows_when_a_row_moves_up_past_the_top_edge() {
    let mut h = chat_list();
    h.user_scroll(2510.);
    h.pass();
    assert_close(h.y_of(50).unwrap(), -10.);
    move_row(&mut h, 70, 0);
    h.pass();
    assert_close(h.y_of(51).unwrap(), -10.);
    assert_close(h.content_y(), -2560.);
    h.assert_contiguous();
    // Rows inserted above the edge keep them in place too.
    h.insert(10, &[50.]);
    h.pass();
    assert_close(h.y_of(52).unwrap(), -10.);
}

#[test]
fn stick_to_start_shows_a_row_moved_to_the_top_edge() {
    let mut h = chat_list();
    h.user_scroll(2500.);
    h.pass();
    move_row(&mut h, 70, 50);
    h.pass();
    assert_close(h.content_y(), -2500.);
    assert_close(h.y_of(50).unwrap(), 0.);
    assert_close(h.y_of(51).unwrap(), 50.);
}

#[test]
fn stick_to_start_keeps_the_pixel_position_when_the_row_at_the_top_edge_moves_up() {
    let mut h = chat_list();
    h.user_scroll(2510.);
    h.pass();
    let below = h.y_of(51).unwrap();
    move_row(&mut h, 50, 0);
    h.pass();
    assert_close(h.content_y(), -2510.);
    // The row above it came down into its place, the rows below didn't move.
    assert_close(h.y_of(50).unwrap(), -10.);
    assert_close(h.y_of(51).unwrap(), below);
    h.assert_contiguous();
    // And then the anchor is a row again.
    h.insert(0, &[50.]);
    h.pass();
    assert_close(h.y_of(51).unwrap(), -10.);
    assert_close(h.content_y(), -2560.);
}

impl Harness {
    /// `first-visible-row` and `last-visible-row` as the widget's bindings compute them: from the
    /// `content-y` that is set and the queries.
    fn bound_range(&self) -> (i32, i32) {
        let top = -self.content_y();
        (
            self.state.query(query::ROW_AT, top + 0.01) as i32,
            self.state.query(query::ROW_AT, top + self.height - 0.01) as i32,
        )
    }

    /// `anchor-offset` as the widget's binding computes it.
    fn bound_anchor_offset(&self) -> f32 {
        let (first, _) = self.bound_range();
        -self.content_y() - self.state.query(query::ROW_TOP, first as f32)
    }

    /// The first and the last row that the last pass put in the viewport.
    fn shown_range(&self) -> (i32, i32) {
        let rows = self.visible_rows();
        (*rows.first().unwrap() as i32, *rows.last().unwrap() as i32)
    }

    /// The bindings give the rows `range` right after a model change, before the layout pass
    /// writes the new `content-y`, and after it, where the pass shows them.
    #[track_caller]
    fn assert_range_through_the_pass(&mut self, range: (i32, i32)) {
        assert_eq!(self.bound_range(), range, "before the pass");
        let offset = self.bound_anchor_offset();
        self.pass();
        assert_eq!(self.bound_range(), range, "after the pass");
        assert_eq!(self.shown_range(), range, "shown by the pass");
        assert_close(self.bound_anchor_offset(), offset);
    }
}

/// A history of 200 rows of 40 px (the unmeasured ones count as the average), scrolled to row 100.
fn history_at_row_100() -> Harness {
    let mut h = Harness::new(rows(200, 40.), false);
    h.user_scroll(4000.);
    h.pass();
    assert_eq!(h.bound_range(), (100, 112));
    assert_eq!(h.shown_range(), (100, 112));
    h
}

#[test]
fn the_visible_range_follows_rows_removed_above_before_the_pass() {
    let mut h = history_at_row_100();
    h.remove(0, 50);
    // Not 100-112: those are the rows 50 further now.
    assert_eq!(h.bound_range(), (50, 62));
    assert_close(h.bound_anchor_offset(), 0.);
    assert_close(h.state.query(query::ROW_TOP, 50.), 4000.);
    h.assert_range_through_the_pass((50, 62));
    assert_close(h.content_y(), -2000.);
    assert_close(h.state.query(query::ROW_TOP, 50.), 2000.);
}

#[test]
fn the_visible_range_follows_rows_inserted_above_before_the_pass() {
    let mut h = history_at_row_100();
    h.insert(0, &[40.; 50]);
    assert_eq!(h.bound_range(), (150, 162));
    h.assert_range_through_the_pass((150, 162));
    assert_close(h.content_y(), -6000.);
}

#[test]
fn the_visible_range_follows_rows_removed_and_inserted_in_one_go() {
    // A page loaded at the end, the start of the window trimmed.
    let mut h = history_at_row_100();
    h.remove(0, 50);
    assert_eq!(h.bound_range(), (50, 62));
    h.insert(150, &[40.; 50]);
    h.assert_range_through_the_pass((50, 62));
    assert_close(h.content_y(), -2000.);

    // Removed above and inserted above, other heights than the estimate.
    h.remove(0, 40);
    assert_eq!(h.bound_range(), (10, 22));
    h.insert(0, &[70.; 20]);
    assert_eq!(h.bound_range(), (30, 42));
    h.insert(5, &[25.; 3]);
    h.remove(1, 2);
    h.assert_range_through_the_pass((31, 43));
}

#[test]
fn the_visible_range_follows_rows_removed_above_a_view_stuck_to_the_end() {
    let mut h = Harness::new(rows(200, 40.), true);
    assert_eq!(h.bound_range(), (187, 199));
    h.remove(0, 50);
    h.assert_range_through_the_pass((137, 149));
    assert!(h.stuck());
    assert_close(h.content_y(), -(6000. - VIEWPORT));
}

#[test]
fn the_visible_range_stays_while_the_end_grows_with_end_growth_duration() {
    let mut h = Harness::new(rows(200, 40.), true);
    h.config().end_growth_duration = 150;
    h.pass();
    h.insert(200, &[40.; 5]);
    // The new rows slide in from where the view was.
    h.assert_range_through_the_pass((187, 199));
    h.settle();
    assert_eq!(h.bound_range(), (192, 204));
    h.remove(0, 50);
    h.assert_range_through_the_pass((142, 154));
}

#[test]
fn the_visible_range_follows_a_row_moved_up_past_the_top_edge_of_a_chat_list() {
    let mut h = chat_list();
    h.user_scroll(2510.);
    h.pass();
    assert_eq!(h.bound_range(), (50, 60));
    // The row at the top edge moves up: the view keeps its pixel position.
    move_row(&mut h, 50, 0);
    h.assert_range_through_the_pass((50, 60));
    assert_close(h.content_y(), -2510.);
    // A row below moves up past the edge: the visible rows stay.
    move_row(&mut h, 70, 0);
    h.assert_range_through_the_pass((51, 61));
}

#[test]
fn the_visible_range_follows_rows_removed_under_a_view_clamped_to_the_end() {
    let mut h = history_at_row_100();
    // Rows 110.. removed: the content ends at row 109, the view goes down to the new end.
    h.remove(110, 90);
    h.assert_range_through_the_pass((97, 109));
}

#[test]
fn the_visible_range_never_points_to_other_rows_than_the_pass_shows() {
    for seed in 1..=12u64 {
        let mut random = Lcg(seed);
        let stuck = seed % 3 == 0;
        let mut h = Harness::new(varied_rows(300), stuck);
        if seed % 4 == 1 {
            h.config().end_growth_duration = 150;
        }
        if seed % 5 == 2 {
            h.config().stick_to_start = true;
        }
        h.pass();
        for step in 0..150 {
            // Scroll somewhere, or not.
            if random.next() % 3 == 0 {
                let distance = (random.next() % 2000) as f32 - 1000.;
                h.user_scroll(distance);
                h.pass();
            }
            h.pass();
            let shown = h.instantiated();
            // A few changes in one go, outside the rows that the pass measures: above them
            // (a history window trimmed or a page loaded before it) or below them.
            let mut first_shown = shown.start;
            let mut after_shown = shown.end;
            for _ in 0..1 + random.next() % 3 {
                let count = 1 + (random.next() % 40) as usize;
                let heights: Vec<f32> =
                    (0..count).map(|_| 20. + (random.next() % 80) as f32).collect();
                match random.next() % 4 {
                    0 if first_shown > 0 => {
                        let index = (random.next() as usize) % first_shown;
                        let count = count.min(first_shown - index);
                        h.remove(index, count);
                        first_shown -= count;
                        after_shown -= count;
                    }
                    // Not at the start of a list stuck to it, where they would show.
                    1 if !(h.state.stick_to_start && h.content_y() >= -0.01) => {
                        let index = (random.next() as usize) % (first_shown + 1);
                        h.insert(index, &heights);
                        first_shown += count;
                        after_shown += count;
                    }
                    // Below, far enough not to bring the end into view.
                    2 if h.ops.heights.len() > after_shown + 60 => {
                        let index = after_shown + 20;
                        let count = count.min(h.ops.heights.len() - index - 40);
                        h.remove(index, count);
                    }
                    _ if !h.stuck() => {
                        let index = h.ops.heights.len();
                        h.insert(index, &heights);
                    }
                    _ => {}
                }
            }
            let context = alloc::format!("seed {seed}, step {step}");
            let before = h.bound_range();
            h.pass();
            assert_eq!(h.bound_range(), before, "{context}: the pass moved the visible rows");
            assert_eq!(h.shown_range(), before, "{context}: the pass shows other rows");
        }
    }
}
