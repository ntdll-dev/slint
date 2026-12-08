// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Scrolling a Flickable by moving the pixels already drawn
//! (`PartialRenderer::enable_scroll_shift`): every frame that the software renderer draws into
//! the buffer of the previous frame must equal the same frame drawn from scratch, and scrolls
//! over a background of one colour must repaint only a part of the visible area.

use std::cell::RefCell;
use std::rc::Rc;

use i_slint_core::partial_renderer::last_repaint;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{PlatformError, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, Model, Rgb8Pixel, VecModel};

slint::slint! {
    #[edition = "1.19"]
    import { AnchoredListView } from "std-widgets.slint";

    export component Scene inherits Window {
        background: #f4f4f0;
        in property <length> plain-x;
        in property <length> plain-y;
        in-out property <length> list-y <=> list.content-y;
        in property <bool> wallpaper;
        in property <length> badge-y: 120px;
        in property <int> label-row: -1;
        in property <string> label;
        in property <int> tint-row: -1;
        in property <[int]> rows;
        in property <bool> layers-behind;
        in property <image> drag-picture;
        pure callback string-to-transfer(string) -> data-transfer;

        // A plain Flickable over a white rectangle, a gradient between them on demand, and a
        // badge over it.
        Rectangle {
            x: 6px;
            y: 8.5px;
            width: 117px;
            height: 150.4px;
            background: white;
            // A cached layer and a translucent opacity below the visible area, behind the
            // content, with a child each reaching up into it.
            if root.layers-behind: Rectangle {
                x: 10px;
                y: 155px;
                width: 20px;
                height: 20px;
                cache-rendering-hint: true;
                background: #c0c0ff;
                Rectangle {
                    y: -100px;
                    width: 20px;
                    height: 80px;
                    background: #ff8080;
                }
            }
            if root.layers-behind: Rectangle {
                x: 40px;
                y: 155px;
                width: 20px;
                height: 20px;
                opacity: 0.7;
                background: #c0ffc0;
                Rectangle {
                    y: -120px;
                    width: 20px;
                    height: 90px;
                    background: #8080ff;
                }
            }
            // A transparent container paints nothing.
            Rectangle {
                if root.wallpaper: Rectangle {
                    background: @linear-gradient(170deg, #ffffff 0%, #8899cc 100%);
                }
                Flickable {
                    content-x: root.plain-x;
                    content-y: root.plain-y;
                    content-height: 1200px;
                    content-width: 400px;
                    for i in 40: Rectangle {
                        x: 3px + Math.mod(i, 3) * 2px;
                        y: i * 29px + 2px;
                        width: 160px;
                        height: 26px;
                        background: i == root.tint-row ? #40c04080 : Math.mod(i, 4) == 0 ? #3080ff40 : transparent;
                        border-radius: 5px;
                        Text {
                            x: 4px;
                            text: "Line " + i + (i == root.label-row ? root.label : "");
                            font-size: 11px;
                            color: #222;
                        }
                    }
                }
            }
            Rectangle {
                x: 70px;
                y: root.badge-y;
                width: 24px;
                height: 24px;
                border-radius: 12px;
                background: #e04040;
            }
        }

        // Below it, a DragArea with an image that follows the pointer during a drag.
        DragArea {
            x: 0px;
            y: 165px;
            width: 120px;
            height: 30px;
            data: root.string-to-transfer("a message");
            allow-copy: true;
            drag-image: root.drag-picture;
            drag-image-offset-x: 12;
            drag-image-offset-y: 12;
        }

        // An AnchoredListView (rows laid out by the runtime) with its scroll bar.
        Rectangle {
            x: 130px;
            y: 8px;
            width: 120px;
            height: 180px;
            background: #fffff8;
            list := AnchoredListView {
                stick-to-end: false;
                align-to-end: false;
                for r in root.rows: Rectangle {
                    height: 20px + Math.mod(r, 3) * 7px;
                    background: Math.mod(r, 5) == 0 ? #ffd0d080 : transparent;
                    Text {
                        x: 4px;
                        text: "Message " + r;
                        font-size: 10px;
                        color: #333;
                    }
                }
            }
        }
    }

    // An AnchoredListView whose rows are a layout (an `Empty`) around a transparent rectangle
    // (an `Empty` too), with a shadow and a badge reaching out of the row: rows loaded above
    // the anchor move the content and the rows by as much, and nothing on screen.
    export component AnchorScene inherits Window {
        background: #f4f4f0;
        in property <[int]> rows;
        in-out property <length> list-y <=> list.content-y;
        Rectangle {
            x: 10px;
            y: 10px;
            width: 200px;
            height: 170px;
            background: #fffff8;
            list := AnchoredListView {
                stick-to-end: false;
                align-to-end: false;
                for r in root.rows: VerticalLayout {
                    padding: 3px;
                    Rectangle {
                        height: 18px + Math.mod(r, 3) * 6px;
                        Rectangle {
                            x: 4px;
                            width: 150px;
                            background: Math.mod(r, 2) == 0 ? #effdde : #ffffff;
                            border-radius: 6px;
                            drop-shadow-blur: 4px;
                            drop-shadow-color: #0006;
                            drop-shadow-offset-y: 2px;
                            Text {
                                x: 6px;
                                text: "Message " + r;
                                font-size: 10px;
                                color: #333;
                            }
                        }
                        if Math.mod(r, 4) == 1: Rectangle {
                            x: 160px;
                            y: -8px;
                            width: 16px;
                            height: 16px;
                            border-radius: 8px;
                            background: #e04040;
                        }
                    }
                }
            }
        }
    }

    // A history of wrapped messages in bubbles, for `scroll_frame_cost`.
    export struct BenchMessage { text: string, out: bool }

    export component BenchScene inherits Window {
        background: #ffffff;
        in property <[BenchMessage]> messages;
        in property <bool> wallpaper;
        in-out property <length> history-y <=> history.content-y;
        Rectangle {
            background: #e6ebee;
            if root.wallpaper: Rectangle {
                background: @linear-gradient(160deg, #dbe8c8 0%, #9fbf9a 100%);
            }
            history := AnchoredListView {
                stick-to-end: false;
                for message in root.messages: Rectangle {
                    height: bubble.height + 8px;
                    bubble := Rectangle {
                        x: message.out ? parent.width - self.width - 16px : 16px;
                        y: 4px;
                        width: 420px;
                        height: text.preferred-height + 26px;
                        border-radius: 12px;
                        background: message.out ? #effdde : #ffffff;
                        text := Text {
                            x: 10px; y: 6px; width: 400px;
                            text: message.text;
                            wrap: word-wrap;
                            font-size: 14px;
                            color: #000;
                        }
                        Text { x: parent.width - 50px; y: parent.height - 18px; text: "12:34"; font-size: 11px; color: #6a8; }
                    }
                }
            }
        }
    }
}

const WIDTH: usize = 260;
const HEIGHT: usize = 200;

thread_local! {
    static NEXT_WINDOWS: RefCell<Vec<Rc<MinimalSoftwareWindow>>> = RefCell::default();
}

struct TestPlatform;
impl slint::platform::Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(NEXT_WINDOWS.with(|w| w.borrow_mut().remove(0)))
    }
}

/// The scene drawn twice: into a buffer that keeps the previous frame (which may move pixels),
/// and from scratch.
struct Pair<C> {
    partial: C,
    partial_window: Rc<MinimalSoftwareWindow>,
    buffer: Vec<Rgb8Pixel>,
    full: C,
    full_window: Rc<MinimalSoftwareWindow>,
}

impl<C: ComponentHandle> Pair<C> {
    /// The two scenes made with `make`, each set up with `setup`.
    fn new(make: impl Fn() -> C, setup: impl Fn(&C)) -> Self {
        slint::platform::set_platform(Box::new(TestPlatform)).ok();
        let partial_window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        let full_window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        NEXT_WINDOWS.with(|w| w.borrow_mut().extend([partial_window.clone(), full_window.clone()]));
        let partial = make();
        let full = make();
        setup(&partial);
        setup(&full);
        for window in [&partial_window, &full_window] {
            window.set_size(slint::PhysicalSize::new(WIDTH as u32, HEIGHT as u32));
        }
        partial.show().unwrap();
        full.show().unwrap();
        Self {
            partial,
            partial_window,
            buffer: vec![Rgb8Pixel::new(1, 2, 3); WIDTH * HEIGHT],
            full,
            full_window,
        }
    }

    fn change(&self, f: impl Fn(&C)) {
        f(&self.partial);
        f(&self.full);
    }

    fn set_scale_factor(&self, scale_factor: f32) {
        for window in [&self.partial_window, &self.full_window] {
            window.window().dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
            // The same buffer: the logical size shrinks.
            window.set_size(slint::PhysicalSize::new(WIDTH as u32, HEIGHT as u32));
        }
    }

    /// Draws a frame both ways and compares them. Returns how much of the window the partial
    /// frame drew (in logical pixels) and whether it moved pixels.
    #[track_caller]
    fn frame(&mut self, what: &str) -> (f32, bool) {
        let mut drawn = None;
        self.partial_window.draw_if_needed(|renderer| {
            renderer.render(&mut self.buffer, WIDTH);
            let (region, shift) = last_repaint();
            let area = region.iter().map(|b| b.area()).sum::<f32>();
            drawn = Some((area, shift.is_some()));
        });
        let mut expected = vec![Rgb8Pixel::new(0, 0, 0); WIDTH * HEIGHT];
        self.full_window.request_redraw();
        assert!(self.full_window.draw_if_needed(|renderer| {
            renderer.render(&mut expected, WIDTH);
        }));
        let mismatches: Vec<(usize, usize)> = self
            .buffer
            .iter()
            .zip(expected.iter())
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(i, _)| (i % WIDTH, i / WIDTH))
            .collect();
        assert!(
            mismatches.is_empty(),
            "{what}: {} pixels differ from a full repaint, first at {:?}",
            mismatches.len(),
            &mismatches[..mismatches.len().min(8)]
        );
        drawn.unwrap_or((0., false))
    }
}

/// The visible area of the plain Flickable, in logical pixels.
const PLAIN_AREA: f32 = 117. * 150.4;

#[test]
fn scrolled_frames_equal_full_frames() {
    let rows = Rc::new(VecModel::from((0..80).collect::<Vec<i32>>()));
    let mut pair = Pair::new(|| Scene::new().unwrap(), |s| s.set_rows(rows.clone().into()));
    pair.frame("first frame");

    // Whole pixels over a white rectangle: the pixels move.
    let (area, moved) = {
        pair.change(|s| s.set_plain_y(-10.));
        pair.frame("scroll down by 10 px")
    };
    assert!(moved, "a scroll over one colour moves pixels");
    assert!(area < PLAIN_AREA / 3., "a moved scroll repaints a strip, not {area} px²");

    pair.change(|s| s.set_plain_y(-3.));
    assert!(pair.frame("scroll up by 7 px").1);

    // A row changes during a scroll, the badge over the list moves.
    pair.change(|s| {
        s.set_plain_y(-31.);
        s.set_label_row(3);
        s.set_label(" changed".into());
    });
    assert!(pair.frame("scroll and a changed row").1);
    pair.change(|s| {
        s.set_plain_y(-45.);
        s.set_badge_y(100.);
    });
    assert!(pair.frame("scroll and a moved badge").1);
    pair.change(|s| {
        s.set_plain_y(-50.);
        s.set_tint_row(4);
    });
    assert!(pair.frame("scroll and a tinted row").1);

    // Half a pixel can't move: repainted as before.
    pair.change(|s| s.set_plain_y(-50.5));
    assert!(!pair.frame("scroll by half a pixel").1);
    pair.change(|s| s.set_plain_y(-40.5));
    assert!(pair.frame("scroll by whole pixels from half a pixel").1);

    // Further than the visible height: repainted as before.
    pair.change(|s| s.set_plain_y(-400.5));
    assert!(!pair.frame("jump").1);

    // Sideways.
    pair.change(|s| s.set_plain_x(-12.));
    assert!(pair.frame("scroll sideways").1);
    pair.change(|s| s.set_plain_x(-4.));
    assert!(pair.frame("scroll sideways back").1);

    // A gradient behind the content doesn't move with it: no pixels move.
    pair.change(|s| s.set_wallpaper(true));
    pair.frame("wallpaper shown");
    pair.change(|s| s.set_plain_y(-420.5));
    let (area, moved) = pair.frame("scroll over a gradient");
    assert!(!moved, "a scroll over a gradient can't move pixels");
    assert!(area >= PLAIN_AREA * 0.9, "a scroll over a gradient repaints all, not {area} px²");
    pair.change(|s| s.set_wallpaper(false));
    pair.frame("wallpaper hidden");

    // Layers behind the content, whose children the renderer may draw itself.
    pair.change(|s| s.set_layers_behind(true));
    pair.frame("layers behind shown");
    for (step, y) in [-410.5, -414.5, -420.5].into_iter().enumerate() {
        pair.change(|s| s.set_plain_y(y));
        pair.frame(&format!("scroll over layers, step {step}"));
    }
    pair.change(|s| s.set_layers_behind(false));
    pair.frame("layers behind hidden");

    // The rows of an AnchoredListView, laid out by the runtime, with a scroll bar over them.
    for (step, y) in [-20., -33., -90., -60., -61.].into_iter().enumerate() {
        pair.change(|s| s.set_list_y(y));
        let (_, moved) = pair.frame(&format!("list step {step}"));
        assert!(moved, "list step {step}: the rows of an AnchoredListView move as pixels");
    }
    // Rows appear and go while scrolling.
    let rows = pair.partial.get_rows();
    let rows = rows.as_any().downcast_ref::<VecModel<i32>>().unwrap();
    rows.remove(2);
    pair.change(|s| s.set_list_y(-70.));
    pair.frame("list row removed while scrolling");
    rows.insert(5, 1000);
    pair.change(|s| s.set_list_y(-74.));
    pair.frame("list row inserted while scrolling");
    rows.set_row_data(6, 1001);
    pair.change(|s| s.set_list_y(-80.));
    pair.frame("list row changed while scrolling");

    // At a fractional scale factor only scrolls by whole device pixels move pixels.
    pair.set_scale_factor(1.25);
    pair.frame("scale factor 1.25");
    pair.change(|s| s.set_plain_y(-436.5));
    assert!(pair.frame("16 px at 1.25 (20 device px)").1);
    pair.change(|s| s.set_plain_y(-438.5));
    assert!(!pair.frame("2 px at 1.25 (2.5 device px)").1);
    pair.change(|s| s.set_plain_y(-430.5));
    assert!(pair.frame("8 px at 1.25 (10 device px)").1);
    for (step, y) in [-100., -104., -96.8].into_iter().enumerate() {
        pair.change(|s| s.set_list_y(y));
        pair.frame(&format!("list at 1.25, step {step}"));
    }
}

/// The image dragged from a DragArea, drawn over everything past the item tree, stays where the
/// pointer is while the Flickable under it scrolls (as when dragging a message over a chat that
/// scrolls), and so does the cursor a renderer draws.
#[test]
fn drag_image_over_a_scroll_equals_full_frames() {
    use slint::platform::PointerEventButton;
    let rows = Rc::new(VecModel::from((0..80).collect::<Vec<i32>>()));
    let picture = {
        let mut buffer = slint::SharedPixelBuffer::<Rgb8Pixel>::new(24, 24);
        for (i, pixel) in buffer.make_mut_slice().iter_mut().enumerate() {
            *pixel = Rgb8Pixel::new((i * 7 % 256) as u8, 40, 200);
        }
        slint::Image::from_rgb8(buffer)
    };
    let mut pair = Pair::new(
        || Scene::new().unwrap(),
        |s| {
            s.set_rows(rows.clone().into());
            s.set_drag_picture(picture.clone());
            s.on_string_to_transfer(Into::into);
        },
    );
    pair.frame("first frame");
    let event = |pair: &Pair<Scene>, event: WindowEvent| {
        pair.change(|s| s.window().dispatch_event(event.clone()))
    };
    let at = |x, y| slint::LogicalPosition::new(x, y);
    event(
        &pair,
        WindowEvent::PointerPressed { position: at(20., 175.), button: PointerEventButton::Left },
    );
    event(&pair, WindowEvent::PointerMoved { position: at(24., 190.) });
    event(&pair, WindowEvent::PointerMoved { position: at(60., 80.) });
    pair.frame("dragging over the list");
    for (step, y) in [-10., -20., -14., -30.].into_iter().enumerate() {
        pair.change(|s| s.set_plain_y(y));
        let (_, moved) = pair.frame(&format!("scroll under the drag image, step {step}"));
        assert!(moved, "step {step}: the scroll moves pixels");
    }
    event(&pair, WindowEvent::PointerMoved { position: at(70., 100.) });
    pair.change(|s| s.set_plain_y(-40.));
    pair.frame("the drag image and the list moving");
    event(
        &pair,
        WindowEvent::PointerReleased { position: at(70., 100.), button: PointerEventButton::Left },
    );
    pair.change(|s| s.set_plain_y(-44.));
    pair.frame("drag over");
}

/// Rows loaded above the anchor of an AnchoredListView (and removed there) move its content
/// by their height and the rows by as much the other way: the pixels of a scroll move, and the
/// rows, where they were on screen, are drawn anew, with what reaches out of them.
#[test]
fn rows_loaded_above_the_anchor_equal_full_frames() {
    let rows = Rc::new(VecModel::from((100..180).collect::<Vec<i32>>()));
    let mut pair = Pair::new(|| AnchorScene::new().unwrap(), |s| s.set_rows(rows.clone().into()));
    pair.frame("first frame");
    pair.change(|s| s.set_list_y(-300.));
    pair.frame("scrolled to the middle");
    let y = pair.partial.get_list_y();
    for (step, count) in [1, 3, 2].into_iter().enumerate() {
        for i in 0..count {
            rows.insert(0, 1000 + step as i32 * 10 + i);
        }
        let (_, moved) = pair.frame(&format!("{count} row(s) loaded above, step {step}"));
        assert!(pair.partial.get_list_y() != y, "step {step}: the anchor keeps the rows in place");
        assert!(moved, "step {step}: the content moved by whole pixels");
    }
    // Loaded above while scrolling.
    rows.insert(0, 2000);
    let y = pair.partial.get_list_y();
    pair.change(|s| s.set_list_y(y - 9.));
    pair.frame("a row loaded above while scrolling");
    // Removed above.
    rows.remove(0);
    rows.remove(0);
    pair.frame("two rows removed above");
}

/// The CPU time of the frames of a scroll through a long history over one colour (with
/// `BENCH_WALLPAPER=1` over a gradient), 920×800, 4 px a frame. Compare with
/// `SLINT_SCROLL_SHIFT=0`:
/// `cargo test -p slint --release --test scroll_shift -- --ignored --nocapture`
#[test]
#[ignore]
fn scroll_frame_cost() {
    const W: usize = 920;
    const H: usize = 800;
    slint::platform::set_platform(Box::new(TestPlatform)).ok();
    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    NEXT_WINDOWS.with(|w| w.borrow_mut().push(window.clone()));
    let scene = BenchScene::new().unwrap();
    window.set_size(slint::PhysicalSize::new(W as u32, H as u32));
    scene.show().unwrap();
    let wallpaper = std::env::var_os("BENCH_WALLPAPER").is_some();
    scene.set_wallpaper(wallpaper);
    let words = ["lorem", "ipsum", "dolor", "sit", "amet", "consectetur", "adipiscing", "elit"];
    let messages: Vec<BenchMessage> = (0..300)
        .map(|i: usize| BenchMessage {
            text: (0..(5 + i * 7 % 40))
                .map(|w| words[(i + w * 3) % words.len()])
                .collect::<Vec<_>>()
                .join(" ")
                .into(),
            out: i.is_multiple_of(3),
        })
        .collect();
    scene.set_messages(Rc::new(VecModel::from(messages)).into());
    let mut buffer = vec![Rgb8Pixel::new(0, 0, 0); W * H];
    let mut y = -2000.;
    scene.set_history_y(y);
    for _ in 0..10 {
        window.request_redraw();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut buffer, W);
        });
    }
    let frames = 300;
    let (mut moved, mut share) = (0, 0.);
    let start = std::time::Instant::now();
    for frame in 0..frames {
        y += if frame / 75 % 2 == 0 { -4. } else { 4. };
        scene.set_history_y(y);
        window.draw_if_needed(|renderer| {
            renderer.render(&mut buffer, W);
        });
        let (region, shift) = last_repaint();
        moved += shift.is_some() as u32;
        share += region.iter().map(|b| b.area()).sum::<f32>() / (W * H) as f32;
    }
    let per_frame = start.elapsed().as_secs_f64() * 1e3 / frames as f64;
    eprintln!(
        "software renderer, scroll{}: {per_frame:.3} ms per frame, {moved} of {frames} frames moved pixels, {:.1}% repainted",
        if wallpaper { " over a gradient" } else { "" },
        share * 100. / frames as f32
    );
}
