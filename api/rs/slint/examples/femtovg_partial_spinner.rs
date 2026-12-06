// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! A 24 px spinner turning forever in a maximized window full of text: what a small animation
//! costs the renderer. After a warm-up it measures for `MEASURE_SECONDS` seconds (10 by default), prints
//! the frames, the CPU time of the process per second and per frame, and the time from
//! `BeforeRendering` to `AfterRendering` of each frame, then quits.
//!
//! ```sh
//! cargo run --release -p slint --example femtovg_partial_spinner
//! SLINT_FEMTOVG_PARTIAL=0 cargo run --release -p slint --example femtovg_partial_spinner
//! SLINT_DEBUG_PARTIAL=1 ... # outline what's repainted
//! ```

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

slint::slint! {
    #[edition = "1.19"]
    export component Main inherits Window {
        title: "FemtoVG partial repaint: spinner";
        preferred-width: 1920px;
        preferred-height: 1200px;
        background: #ffffff;

        in property <[string]> lines;

        for line[i] in root.lines: Text {
            x: 80px;
            y: 8px + i * 19px;
            width: parent.width - 100px;
            text: line;
            font-size: 14px;
            color: Math.mod(i, 3) == 0 ? #222222 : #555555;
            overflow: elide;
        }

        // The spinner: a ring with a gap, turning once a second.
        Rectangle {
            x: 30px;
            y: 30px;
            width: 24px;
            height: 24px;
            transform-rotation: Math.mod(animation-tick() / 1ms, 1000) * 0.36deg;
            Rectangle {
                border-width: 3px;
                border-radius: 12px;
                border-color: #3a90f0;
            }
            Rectangle {
                x: 0px;
                y: 9px;
                width: 8px;
                height: 6px;
                background: root.background;
            }
        }
    }
}

const WORDS: &[&str] = &[
    "partial",
    "repaint",
    "spinner",
    "Telegram",
    "message",
    "FemtoVG",
    "buffer",
    "age",
    "damage",
    "region",
    "Привет",
    "мир",
    "typing",
    "dots",
    "chat",
    "list",
    "window",
    "frame",
    "Wayland",
    "compositor",
    "OpenGL",
    "Mesa",
    "Radeon",
    "scissor",
    "layer",
    "shadow",
    "text",
    "glyph",
];

fn lines(count: usize) -> Vec<slint::SharedString> {
    let mut seed = 12345u32;
    let mut next = move || {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (seed >> 16) as usize
    };
    (0..count)
        .map(|_| {
            let mut line = String::new();
            while line.len() < 260 {
                line.push_str(WORDS[next() % WORDS.len()]);
                line.push(' ');
            }
            line.into()
        })
        .collect()
}

/// User and system time of the process so far.
fn process_cpu_time() -> Duration {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    // The fields after the command name, which is in parentheses.
    let fields: Vec<&str> = stat
        .rsplit_once(')')
        .map(|(_, rest)| rest.split_whitespace().collect())
        .unwrap_or_default();
    let ticks = |i: usize| fields.get(i).and_then(|f| f.parse::<u64>().ok()).unwrap_or(0);
    // utime and stime are fields 14 and 15 of the line, 12 and 13 after the name; 100 ticks/s.
    Duration::from_millis((ticks(11) + ticks(12)) * 10)
}

#[derive(Default)]
struct Measurement {
    started: Option<(Instant, Duration)>,
    before: Option<Instant>,
    draw_times: Vec<Duration>,
}

fn main() -> Result<(), slint::PlatformError> {
    let seconds: u64 =
        std::env::var("MEASURE_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(10);
    let main = Main::new()?;
    main.set_lines(std::rc::Rc::new(slint::VecModel::from(lines(64))).into());
    main.window().set_maximized(true);

    let measurement = Rc::new(RefCell::new(Measurement::default()));
    main.window()
        .set_non_drawing_rendering_notifier({
            let measurement = measurement.clone();
            move |state, _| {
                let mut m = measurement.borrow_mut();
                match state {
                    slint::RenderingState::BeforeRendering => m.before = Some(Instant::now()),
                    slint::RenderingState::AfterRendering => {
                        if let (Some(_), Some(before)) = (m.started, m.before.take()) {
                            m.draw_times.push(before.elapsed());
                        }
                    }
                    _ => {}
                }
            }
        })
        .expect("no other rendering notifier");

    // Warm up: the first frames load fonts and fill the glyph atlas.
    let start_timer = slint::Timer::default();
    start_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(2), {
        let measurement = measurement.clone();
        move || measurement.borrow_mut().started = Some((Instant::now(), process_cpu_time()))
    });
    let stop_timer = slint::Timer::default();
    stop_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(2 + seconds), {
        let measurement = measurement.clone();
        let window = main.as_weak();
        move || {
            let m = measurement.borrow();
            let (started, cpu_at_start) = m.started.unwrap();
            let wall = started.elapsed().as_secs_f64();
            let cpu = (process_cpu_time() - cpu_at_start).as_secs_f64();
            let mut draw = m.draw_times.clone();
            draw.sort();
            let frames = draw.len().max(1);
            let percentile =
                |p: f64| draw[((draw.len() - 1) as f64 * p) as usize].as_secs_f64() * 1e3;
            let mean = draw.iter().sum::<Duration>().as_secs_f64() * 1e3 / frames as f64;
            if let Some(window) = window.upgrade() {
                let size = window.window().size();
                println!(
                    "window {}x{} @ {}, SLINT_FEMTOVG_PARTIAL={}",
                    size.width,
                    size.height,
                    window.window().scale_factor(),
                    std::env::var("SLINT_FEMTOVG_PARTIAL").unwrap_or_default()
                );
            }
            println!(
                "{} frames in {wall:.1} s ({:.1} fps); CPU {:.1}% of a core, {:.2} ms per frame; \
                 BeforeRendering..AfterRendering mean {mean:.2} ms, p50 {:.2} ms, p95 {:.2} ms",
                draw.len(),
                draw.len() as f64 / wall,
                cpu * 100. / wall,
                cpu * 1e3 / frames as f64,
                percentile(0.5),
                percentile(0.95),
            );
            slint::quit_event_loop().ok();
        }
    });

    main.run()
}
