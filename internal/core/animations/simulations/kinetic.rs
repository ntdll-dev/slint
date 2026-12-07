// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

//! The fling after a touchpad scroll gesture, as Telegram Desktop's `KineticScroller`
//! (lib_ui `ui/widgets/kinetic_scroller.cpp`) does it.
//!
//! The release velocity is the movement of the last 150 ms of the gesture divided by its time,
//! and the velocity decays as `v0 * exp(-4 t)`: the whole throw is `v0 / 4`. The fling ends once
//! the remaining throw can't move half a pixel, or at the scroll limit.

use crate::animations::Instant;
use crate::animations::simulations::{Direction, PositionSimulation, Simulation};
use core::time::Duration;
#[cfg(not(feature = "std"))]
use num_traits::Float;

/// The velocity decays as `v0 * exp(-FRICTION * t)`, in 1 / s.
pub const FRICTION: f32 = 4.;

/// The release velocity is measured over this trailing window of the gesture.
pub const VELOCITY_WINDOW: Duration = Duration::from_millis(150);

/// The fling ends once the remaining throw is below this many logical pixels.
pub const REMAINING_THRESHOLD: f32 = 0.5;

/// The release velocity (logical pixels per second) of a gesture whose deltas were `samples`,
/// in the order they came, when it ended at `now`.
///
/// Like `KineticScroller::dragVelocity`: the window starts at the first sample of the last
/// [`VELOCITY_WINDOW`], whose own delta is the movement before the window and is left out
/// (unless it's the only one).
pub fn release_velocity(samples: &[(Instant, [f32; 2])], now: Instant) -> [f32; 2] {
    let Some(first) = samples.iter().position(|(time, _)| *time + VELOCITY_WINDOW >= now) else {
        return [0., 0.];
    };
    let first_time = samples[first].0;
    if now <= first_time {
        return [0., 0.];
    }
    let from = if first + 1 == samples.len() { first } else { first + 1 };
    let sum = samples[from..]
        .iter()
        .fold([0f32, 0f32], |sum, (_, delta)| [sum[0] + delta[0], sum[1] + delta[1]]);
    let scale = 1. / (now - first_time).as_secs_f32();
    [sum[0] * scale, sum[1] * scale]
}

/// Whether a fling with these release velocities moves at all.
pub fn throws(velocity: [f32; 2]) -> bool {
    velocity[0].abs().max(velocity[1].abs()) / FRICTION >= REMAINING_THRESHOLD
}

/// The fling of one axis.
pub struct KineticFling {
    limit_value: core::pin::Pin<alloc::boxed::Box<crate::Property<f32>>>,
    velocity: f32,
    /// The largest release velocity of both axes: like Telegram Desktop, all axes stop together.
    stop_velocity: f32,
    direction: Direction,
    start_time: Instant,
    traveled: f32,
    finished: bool,
}

impl KineticFling {
    /// `limit_value` is the scroll limit in the direction of `velocity`.
    pub fn new(
        limit_value: core::pin::Pin<alloc::boxed::Box<crate::Property<f32>>>,
        velocity: f32,
        stop_velocity: f32,
    ) -> Self {
        Self::new_internal(limit_value, velocity, stop_velocity, crate::animations::current_tick())
    }

    fn new_internal(
        limit_value: core::pin::Pin<alloc::boxed::Box<crate::Property<f32>>>,
        velocity: f32,
        stop_velocity: f32,
        start_time: Instant,
    ) -> Self {
        Self {
            limit_value,
            velocity,
            stop_velocity: stop_velocity.abs().max(velocity.abs()),
            direction: if velocity >= 0. { Direction::Increasing } else { Direction::Decreasing },
            start_time,
            traveled: 0.,
            finished: velocity == 0.,
        }
    }

    fn decay(&self, now: Instant) -> f32 {
        (-FRICTION * now.duration_since(self.start_time).as_secs_f32()).exp()
    }

    fn rests(&self, decay: f32) -> bool {
        self.stop_velocity * decay / FRICTION < REMAINING_THRESHOLD
    }
}

impl Simulation for KineticFling {
    fn step(&mut self, current: &mut f32, new_tick: Instant) -> bool {
        if self.finished {
            return true;
        }
        let decay = self.decay(new_tick);
        let position = self.velocity * (1. - decay) / FRICTION;
        // Apply increments: virtualized views may move the content between frames.
        *current += position - self.traveled;
        self.traveled = position;
        let limit = self.limit_value.as_ref().get();
        let clamped = match self.direction {
            Direction::Increasing => *current >= limit,
            Direction::Decreasing => *current <= limit,
        };
        if clamped {
            *current = limit;
        }
        self.finished = clamped || self.rests(decay);
        self.finished
    }
}

impl PositionSimulation for KineticFling {
    fn remaining_distance(&self, now: Instant) -> f32 {
        let decay = self.decay(now);
        if self.finished || self.rests(decay) { 0. } else { self.velocity * decay / FRICTION }
    }

    fn remaining_velocity(&self, now: Instant) -> f32 {
        let decay = self.decay(now);
        if self.finished || self.rests(decay) { 0. } else { self.velocity * decay }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animations::simulations::{assert_approx_eq, test_limit_property};

    fn ms(millis: u64) -> Instant {
        Instant::from_millis(millis)
    }

    #[test]
    fn velocity_of_the_last_150_ms_without_the_first_sample() {
        // 10 px every 10 ms, then the gesture ends 10 ms after the last delta.
        let samples: alloc::vec::Vec<_> =
            (0..=30).map(|i| (ms(1000 + i * 10), [0., 10.])).collect();
        // The window starts at the sample at 1160 ms (>= 1310 - 150); the 14 deltas after it
        // are 140 px over 150 ms.
        let velocity = release_velocity(&samples, ms(1310));
        assert_approx_eq!(velocity[0], 0.);
        assert_approx_eq!(velocity[1], 140. / 0.15);
    }

    #[test]
    fn velocity_of_a_single_sample_and_of_an_old_gesture() {
        let velocity = release_velocity(&[(ms(100), [-20., 5.])], ms(110));
        assert_approx_eq!(velocity[0], -2000.);
        assert_approx_eq!(velocity[1], 500.);
        assert_eq!(release_velocity(&[(ms(100), [-20., 5.])], ms(100)), [0., 0.]);
        assert_eq!(release_velocity(&[(ms(100), [-20., 5.])], ms(251)), [0., 0.]);
        assert_eq!(release_velocity(&[], ms(100)), [0., 0.]);
    }

    #[test]
    fn throw_threshold() {
        assert!(!throws([1.9, -1.9]));
        assert!(throws([0., -2.]));
    }

    #[test]
    fn decays_exponentially_and_throws_v0_over_friction() {
        let start = ms(0);
        let mut fling =
            KineticFling::new_internal(test_limit_property(-100_000.), -2000., 0., start);
        let mut current = 0.;
        assert!(!fling.step(&mut current, ms(250)));
        // v0 (1 - e^-1) / 4 after a quarter of a second.
        assert_approx_eq!(current, -2000. * (1. - (-1f32).exp()) / 4.);
        assert_approx_eq!(fling.remaining_velocity(ms(250)), -2000. * (-1f32).exp());
        assert_approx_eq!(fling.remaining_distance(ms(250)), -500. * (-1f32).exp());
        // The remaining throw 500 e^-4t falls below half a pixel at t = ln(1000) / 4 ≈ 1.727 s.
        assert!(!fling.step(&mut current, ms(1700)));
        assert!(fling.step(&mut current, ms(1730)));
        assert!((current + 500.).abs() < REMAINING_THRESHOLD);
        assert_eq!(fling.remaining_velocity(ms(1730)), 0.);
    }

    #[test]
    fn stops_at_the_limit() {
        let mut fling = KineticFling::new_internal(test_limit_property(0.), 4000., 0., ms(0));
        let mut current = -100.;
        assert!(fling.step(&mut current, ms(200)));
        assert_eq!(current, 0.);
    }

    #[test]
    fn axes_stop_together_with_the_faster_one() {
        let mut slow = KineticFling::new_internal(test_limit_property(0.), 10., 2000., ms(0));
        let mut current = -1000.;
        // Alone, 10 px/s would rest at once (2.5 px throw falls below 0.5 px at ~0.4 s).
        assert!(!slow.step(&mut current, ms(1000)));
        assert!(slow.step(&mut current, ms(1730)));
    }
}
