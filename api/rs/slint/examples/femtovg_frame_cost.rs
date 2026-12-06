// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! What a frame costs the CPU in a big tree of items, like a messenger window: a chat list of
//! 350 rows (not virtualized), a history in an `AnchoredListView` of 200 rows of text, a header
//! and a side panel, about 3000 items in all. `MODE` selects what changes:
//!
//! - `anim` (default): three 6 px typing dots in the header, animated forever.
//! - `scroll`: the history scrolls by a few pixels every frame.
//! - `resize`: the window's width and height change every frame (only the width with
//!   `WIDTH_ONLY=1`).
//! - `steps`: the window is resized through the windowing system like Tetogram's renderer
//!   benchmark does it: a series of ten sizes (both sides, then back), three times by default
//!   (`ROUNDS`), each `set_size` followed by a wait for the next frame and a 30 ms pause. It
//!   prints the time from `set_size` to the end of the next frame (latency), the frames drawn
//!   and the late ones. `ANIM=1` keeps the typing dots animated meanwhile; `WIDTH_ONLY=1`
//!   changes only the width; `PAUSE_MS` sets the pause (30 ms by default).
//!
//! `BUSY_MS` keeps the main thread busy for that long at the end of every frame. Frames
//! repainted in part leave the CPU idle most of the time, and with a power-saving CPU governor
//! (amd-pstate-epp with the `power` preference, for example) the core then runs at a lower
//! clock and wakes up later: a resize after cheap frames takes longer than after full repaints
//! although it does the same work. `BUSY_MS=1.5` with partial repaints loads the CPU about as
//! much as full repaints do.
//!
//! After a warm-up it measures for `MEASURE_SECONDS` seconds (10 by default), prints the frames,
//! the CPU time of the process per second and per frame, and the time from `BeforeRendering` to
//! `AfterRendering`, then quits.
//!
//! ```sh
//! cargo run --release -p slint --example femtovg_frame_cost
//! MODE=scroll cargo run --release -p slint --example femtovg_frame_cost
//! SLINT_FEMTOVG_PARTIAL=0 ... # full repaints
//! ```

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

slint::slint! {
    #[edition = "1.19"]
    import { AnchoredListView } from "std-widgets.slint";

    export struct Chat { name: string, preview: string, time: string, unread: int }
    export struct Message { text: string, time: string, out: bool }

    component Icon inherits Rectangle {
        width: 20px;
        height: 20px;
        border-radius: 4px;
        background: #e0e6ee;
        Rectangle { x: 5px; y: 5px; width: 10px; height: 10px; border-radius: 5px; background: #8899aa; }
    }

    export component Main inherits Window {
        title: "FemtoVG frame cost: a big tree";
        preferred-width: 1600px;
        preferred-height: 1000px;
        background: #ffffff;

        in property <[Chat]> chats;
        in property <[Message]> messages;
        in property <bool> animate: true;
        in-out property <length> history-y <=> history.content-y;
        in-out property <bool> stick <=> history.stick-to-end;

        // The side panel: a column of icons.
        Rectangle {
            x: 0px;
            width: 64px;
            background: #f1f3f6;
            for i in 40: Rectangle {
                x: 12px;
                y: 10px + i * 24px;
                width: 40px;
                height: 20px;
                Icon { x: 10px; }
                Text { x: 32px; text: i; font-size: 9px; color: #778; }
            }
        }

        // The chat list: every row instantiated.
        chat-list := Flickable {
            x: 64px;
            width: 360px;
            content-height: root.chats.length * 62px;
            for chat[i] in root.chats: Rectangle {
                y: i * 62px;
                height: 62px;
                width: 360px;
                background: i == 3 ? #3a90f0 : transparent;
                // A round avatar clipping its picture, like a photo.
                Rectangle {
                    x: 10px; y: 7px; width: 48px; height: 48px; border-radius: 24px;
                    clip: true;
                    Rectangle {
                        x: -4px; y: -4px; width: 56px; height: 56px;
                        background: @linear-gradient(135deg, hsv(Math.mod(i * 37, 360), 0.5, 0.9), hsv(Math.mod(i * 37 + 60, 360), 0.6, 0.7));
                    }
                    Text { text: "AB"; color: white; font-size: 16px; }
                }
                Text { x: 68px; y: 9px; width: 200px; text: chat.name; font-size: 14px; font-weight: 600; overflow: elide; }
                Text { x: 68px; y: 33px; width: 240px; text: chat.preview; font-size: 13px; color: #778; overflow: elide; }
                Text { x: 300px; y: 9px; width: 50px; text: chat.time; font-size: 11px; color: #99a; horizontal-alignment: right; }
                if chat.unread > 0: Rectangle {
                    x: 324px; y: 34px; width: 26px; height: 20px; border-radius: 10px; background: #4cae4f;
                    Text { text: chat.unread; color: white; font-size: 11px; }
                }
                Rectangle { x: 68px; y: 61px; width: 292px; height: 1px; background: #eef; }
            }
        }

        Rectangle { x: 424px; width: 1px; background: #dde; }

        // The header with the typing dots.
        Rectangle {
            x: 425px;
            y: 0px;
            width: parent.width - 425px;
            height: 54px;
            background: #ffffff;
            Text { x: 20px; y: 8px; text: "Some chat"; font-size: 15px; font-weight: 600; }
            Text { x: 46px; y: 30px; text: "typing"; font-size: 13px; color: #3a90f0; }
            for d in 3: Rectangle {
                x: 20px + d * 8px;
                y: 36px;
                width: 6px;
                height: 6px;
                border-radius: 3px;
                background: #3a90f0;
                opacity: root.animate
                    ? 0.3 + 0.7 * Math.abs(Math.sin((Math.mod(animation-tick() / 1ms, 1200) / 1200 - d * 0.2) * 180deg))
                    : 1;
            }
            for i in 6: Icon { x: parent.width - 40px - i * 32px; y: 17px; }
            Rectangle { y: parent.height - 1px; height: 1px; background: #dde; }
        }

        // The history.
        history := AnchoredListView {
            x: 425px;
            y: 54px;
            width: parent.width - 425px;
            height: parent.height - 54px - 50px;
            estimated-row-height: 60px;
            for message[i] in root.messages: Rectangle {
                height: bubble.height + 8px;
                bubble := Rectangle {
                    x: message.out ? parent.width - self.width - 20px : 20px;
                    y: 4px;
                    width: min(560px, parent.width - 120px);
                    height: body.preferred-height + 30px;
                    border-radius: 12px;
                    background: message.out ? #e1f7d5 : #f4f4f7;
                    drop-shadow-blur: 2px;
                    drop-shadow-color: #0002;
                    Text { x: 12px; y: 6px; text: "Name " + i; font-size: 13px; color: #3a90f0; font-weight: 600; }
                    // A reply quote clipped to rounded corners, every fifth message.
                    if Math.mod(i, 5) == 0: Rectangle {
                        x: parent.width - 34px; y: 4px; width: 26px; height: 16px; border-radius: 4px;
                        clip: true;
                        background: #3a90f022;
                        Rectangle { x: 0px; width: 3px; background: #3a90f0; }
                    }
                    body := Text {
                        x: 12px;
                        y: 24px;
                        width: parent.width - 24px;
                        text: message.text;
                        font-size: 14px;
                        wrap: word-wrap;
                    }
                    Text { x: parent.width - 52px; y: parent.height - 18px; text: message.time; font-size: 11px; color: #99a; }
                    if message.out: Rectangle { x: parent.width - 16px; y: parent.height - 14px; width: 8px; height: 8px; border-radius: 4px; background: #4cae4f; }
                }
            }
        }

        // The composer, in a layer (opacity) with a shadow above it.
        Rectangle {
            x: 425px;
            y: parent.height - 50px;
            width: parent.width - 425px;
            height: 50px;
            background: #ffffff;
            opacity: 0.98;
            drop-shadow-blur: 6px;
            drop-shadow-color: #0003;
            Rectangle { height: 1px; y: 0px; background: #dde; }
            Text { x: 52px; text: "Write a message…"; font-size: 14px; color: #99a; }
            for i in 3: Icon { x: i == 0 ? 16px : parent.width - 40px - (i - 1) * 32px; y: 15px; }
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

struct Rng(u32);
impl Rng {
    fn next(&mut self) -> usize {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (self.0 >> 16) as usize
    }
    fn words(&mut self, min_len: usize) -> String {
        let mut s = String::new();
        while s.len() < min_len {
            s.push_str(WORDS[self.next() % WORDS.len()]);
            s.push(' ');
        }
        s.trim_end().into()
    }
}

/// User and system time of the process so far.
fn process_cpu_time() -> Duration {
    cpu_time("/proc/self/stat")
}

/// User and system time of the calling thread (the main thread, which runs Slint) so far.
fn thread_cpu_time() -> Duration {
    cpu_time("/proc/thread-self/stat")
}

fn cpu_time(stat_file: &str) -> Duration {
    let stat = std::fs::read_to_string(stat_file).unwrap_or_default();
    let fields: Vec<&str> = stat
        .rsplit_once(')')
        .map(|(_, rest)| rest.split_whitespace().collect())
        .unwrap_or_default();
    let ticks = |i: usize| fields.get(i).and_then(|f| f.parse::<u64>().ok()).unwrap_or(0);
    // utime and stime, 100 ticks/s.
    Duration::from_millis((ticks(11) + ticks(12)) * 10)
}

#[derive(Default)]
struct Measurement {
    started: Option<(Instant, Duration, Duration)>,
    before: Option<Instant>,
    draw_times: Vec<Duration>,
    frame_starts: Vec<Instant>,
    /// Items visited by the computation of the dirty region: the most in a frame (all of them,
    /// in the first frame), and the sum over the measured frames.
    visited_max: usize,
    visited_sum: usize,
    /// `steps`: when the size of step `n` was set, until its frame is drawn.
    resize_sent: Option<(Instant, usize)>,
    /// `steps`: from `set_size` to the end of the next frame.
    latencies: Vec<Duration>,
}

fn main() -> Result<(), slint::PlatformError> {
    let seconds: u64 =
        std::env::var("MEASURE_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(10);
    let mode = std::env::var("MODE").unwrap_or_else(|_| "anim".into());
    let main = Main::new()?;
    let mut rng = Rng(12345);
    let chats: Vec<Chat> = (0..350)
        .map(|i| Chat {
            name: rng.words(10).into(),
            preview: rng.words(60).into(),
            time: format!("{:02}:{:02}", i % 24, (i * 7) % 60).into(),
            unread: if i % 4 == 0 { (i % 9) as i32 + 1 } else { 0 },
        })
        .collect();
    let messages: Vec<Message> = (0..200)
        .map(|i| {
            let len = 20 + rng.next() % 300;
            Message {
                text: rng.words(len).into(),
                time: format!("{:02}:{:02}", i % 24, (i * 7) % 60).into(),
                out: rng.next() % 3 == 0,
            }
        })
        .collect();
    main.set_chats(Rc::new(slint::VecModel::from(chats)).into());
    main.set_messages(Rc::new(slint::VecModel::from(messages)).into());
    main.set_animate(mode == "anim" || std::env::var("ANIM").is_ok_and(|v| v == "1"));

    let measurement = Rc::new(RefCell::new(Measurement::default()));
    let stepper: Rc<RefCell<Option<Rc<dyn Fn(usize)>>>> = Rc::new(RefCell::new(None));
    let busy = std::env::var("BUSY_MS")
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .map(|ms| Duration::from_secs_f64(ms / 1e3));
    main.window()
        .set_non_drawing_rendering_notifier({
            let measurement = measurement.clone();
            let stepper = stepper.clone();
            move |state, _| {
                let mut m = measurement.borrow_mut();
                match state {
                    slint::RenderingState::BeforeRendering => m.before = Some(Instant::now()),
                    slint::RenderingState::AfterRendering => {
                        let visited = i_slint_core::partial_renderer::last_visited_items();
                        m.visited_max = m.visited_max.max(visited);
                        if let (Some(_), Some(before)) = (m.started, m.before.take()) {
                            m.visited_sum += visited;
                            m.draw_times.push(before.elapsed());
                            m.frame_starts.push(Instant::now());
                        }
                        // `BUSY_MS`: the frame costs that much more CPU (after it is measured).
                        if let Some(busy) = busy {
                            let start = Instant::now();
                            while start.elapsed() < busy {
                                std::hint::spin_loop();
                            }
                        }
                        // `steps`: the frame of the new size; the next one after the pause.
                        if let Some((sent, n)) = m.resize_sent.take() {
                            m.latencies.push(sent.elapsed());
                            if let Some(step) = stepper.borrow().clone() {
                                let pause = std::env::var("PAUSE_MS")
                                    .ok()
                                    .and_then(|s| s.parse().ok())
                                    .unwrap_or(30);
                                slint::Timer::single_shot(
                                    Duration::from_millis(pause),
                                    move || step(n + 1),
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }
        })
        .expect("no other rendering notifier");

    let width_only = std::env::var("WIDTH_ONLY").is_ok_and(|v| v == "1");
    // Scrolling or resizing: a change every 6 ms (more than one per frame at 165 Hz).
    let driver = slint::Timer::default();
    let step = Rc::new(std::cell::Cell::new(0u32));
    match mode.as_str() {
        "scroll" => driver.start(slint::TimerMode::Repeated, Duration::from_millis(6), {
            let main = main.as_weak();
            let step = step.clone();
            move || {
                let Some(main) = main.upgrade() else { return };
                main.set_stick(false);
                let n = step.get();
                step.set(n + 1);
                // Up and down over 3000 px of history, 4 px a step.
                let phase = (n % 1500) as f32;
                let offset = if phase < 750. { phase * 4. } else { (1500. - phase) * 4. };
                main.set_history_y(-(2000. + offset));
            }
        }),
        "resize" => driver.start(slint::TimerMode::Repeated, Duration::from_millis(6), {
            let main = main.as_weak();
            let step = step.clone();
            move || {
                let Some(main) = main.upgrade() else { return };
                let n = step.get();
                step.set(n + 1);
                // Like dragging a corner: both sides change, by 4 and 2 px a step.
                let phase = (n % 200) as f32;
                let d = if phase < 100. { phase } else { 200. - phase };
                let h = if width_only { 800. } else { 800. + d * 2. };
                main.window().set_size(slint::LogicalSize::new(1200. + d * 4., h));
            }
        }),
        _ => {}
    }

    // `steps`: one size after another, each once the frame of the previous one is drawn.
    if mode == "steps" {
        let rounds: usize = std::env::var("ROUNDS").ok().and_then(|s| s.parse().ok()).unwrap_or(3);
        // The sizes of Tetogram's renderer benchmark, from a 1280x800 window.
        let sizes: Vec<(f32, f32)> = [
            (900., 620.),
            (1000., 700.),
            (1100., 760.),
            (1250., 820.),
            (1400., 900.),
            (1600., 1000.),
            (1500., 950.),
            (1300., 850.),
            (1000., 680.),
            (1280., 800.),
        ]
        .into_iter()
        .map(|(w, h)| (w, if width_only { 800. } else { h }))
        .collect();
        let step_fn: Rc<dyn Fn(usize)> = Rc::new({
            let main = main.as_weak();
            let measurement = measurement.clone();
            let stepper = stepper.clone();
            let mode = mode.clone();
            move |n| {
                let Some(main) = main.upgrade() else { return };
                if n == sizes.len() * rounds {
                    report(&measurement.borrow(), &mode, &main);
                    slint::quit_event_loop().ok();
                    return;
                }
                let (w, h) = sizes[n % sizes.len()];
                measurement.borrow_mut().resize_sent = Some((Instant::now(), n));
                main.window().set_size(slint::LogicalSize::new(w, h));
                // No frame for this size (the windowing system didn't apply it): go on after a
                // second.
                let measurement = measurement.clone();
                let stepper = stepper.clone();
                slint::Timer::single_shot(Duration::from_secs(1), move || {
                    let lost = measurement.borrow().resize_sent.is_some_and(|(_, i)| i == n);
                    if lost {
                        eprintln!("no frame for size {w}x{h}");
                        measurement.borrow_mut().resize_sent = None;
                        if let Some(step) = stepper.borrow().clone() {
                            step(n + 1);
                        }
                    }
                });
            }
        });
        *stepper.borrow_mut() = Some(step_fn.clone());
        main.window().set_size(slint::LogicalSize::new(1280., 800.));
        slint::Timer::single_shot(Duration::from_secs(2), {
            let measurement = measurement.clone();
            move || {
                measurement.borrow_mut().started =
                    Some((Instant::now(), process_cpu_time(), thread_cpu_time()));
                step_fn(0);
            }
        });
    }
    let start_timer = slint::Timer::default();
    let stop_timer = slint::Timer::default();
    if mode != "steps" {
        start_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(2), {
            let measurement = measurement.clone();
            move || {
                measurement.borrow_mut().started =
                    Some((Instant::now(), process_cpu_time(), thread_cpu_time()))
            }
        });
        stop_timer.start(slint::TimerMode::SingleShot, Duration::from_secs(2 + seconds), {
            let measurement = measurement.clone();
            let window = main.as_weak();
            let mode = mode.clone();
            move || {
                if let Some(window) = window.upgrade() {
                    report(&measurement.borrow(), &mode, &window);
                }
                slint::quit_event_loop().ok();
            }
        });
    }

    main.run()
}

fn report(m: &Measurement, mode: &str, window: &Main) {
    let (started, cpu_at_start, thread_cpu_at_start) = m.started.unwrap();
    let wall = started.elapsed().as_secs_f64();
    let cpu = (process_cpu_time() - cpu_at_start).as_secs_f64();
    let thread_cpu = (thread_cpu_time() - thread_cpu_at_start).as_secs_f64();
    let percentile = |v: &[Duration], p: f64| {
        let mut v = v.to_vec();
        v.sort();
        v.get(((v.len().max(1) - 1) as f64 * p) as usize).map_or(0., |d| d.as_secs_f64() * 1e3)
    };
    let draw = &m.draw_times;
    let frames = draw.len().max(1);
    let mean = draw.iter().sum::<Duration>().as_secs_f64() * 1e3 / frames as f64;
    // Frame intervals longer than 1.5 refresh periods (at 165 Hz) count as missed.
    let missed =
        m.frame_starts.windows(2).filter(|w| (w[1] - w[0]).as_secs_f64() > 1.5 / 165.).count();
    let size = window.window().size();
    println!(
        "MODE={mode}, window {}x{} @ {}, SLINT_FEMTOVG_PARTIAL={}",
        size.width,
        size.height,
        window.window().scale_factor(),
        std::env::var("SLINT_FEMTOVG_PARTIAL").unwrap_or_default()
    );
    println!(
        "{} frames in {wall:.1} s ({:.1} fps, {missed} late); CPU {:.1}% of a core, \
         {:.2} ms per frame ({:.2} ms in the main thread); \
         BeforeRendering..AfterRendering mean {mean:.2} ms, p50 {:.2} ms, p95 {:.2} ms",
        draw.len(),
        draw.len() as f64 / wall,
        cpu * 100. / wall,
        cpu * 1e3 / frames as f64,
        thread_cpu * 1e3 / frames as f64,
        percentile(draw, 0.5),
        percentile(draw, 0.95),
    );
    println!(
        "items visited for the dirty region: {:.0} per frame, {} at most",
        m.visited_sum as f64 / frames as f64,
        m.visited_max
    );
    if !m.latencies.is_empty() {
        let l = &m.latencies;
        println!(
            "{} resizes: set_size..AfterRendering p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms; \
             {:.2} frames and {:.2} ms of main thread CPU per resize",
            l.len(),
            percentile(l, 0.5),
            percentile(l, 0.95),
            percentile(l, 1.0),
            draw.len() as f64 / l.len() as f64,
            thread_cpu * 1e3 / l.len() as f64,
        );
    }
}
