// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Partial repainting with OpenGL: every frame drawn into a back buffer that still holds an
//! earlier frame (as a swap chain of one, two or three buffers hands them out) must equal the
//! same frame drawn from scratch, which `take_snapshot` draws offscreen.
//!
//! The buffers are EGL pbuffers on an EGL device (Mesa's surfaceless platform, no window
//! system). Without one the test passes without drawing, unless `SLINT_TEST_REQUIRE_EGL` is set.
//!
//! Tetogram: scrolls that move the pixels drawn already (`PartialRenderer::enable_scroll_shift`,
//! through the frame store) are checked the same way, and `scroll_frame_cost` (ignored) measures
//! the CPU time of scroll frames.

#![cfg(all(feature = "opengl", target_os = "linux"))]

use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;

use glow::HasContext;
use glutin::api::egl;
use glutin::config::{Api, ConfigSurfaceTypes, ConfigTemplateBuilder};
use glutin::context::{ContextApi, ContextAttributesBuilder, Version};
use glutin::prelude::*;
use glutin::surface::{PbufferSurface, SurfaceAttributesBuilder};
use i_slint_core::api::{PhysicalSize, Window};
use i_slint_core::platform::{Platform, PlatformError, WindowEvent};
use i_slint_core::renderer::Renderer;
use i_slint_core::window::WindowAdapter;
use i_slint_renderer_femtovg::opengl::OpenGLInterface;
use i_slint_renderer_femtovg::{DamageRect, FemtoVGOpenGLRenderer};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

slint::slint! {
    #[edition = "1.19"]
    import { AnchoredListView } from "std-widgets.slint";

    export component Scene inherits Window {
        background: #f4f4f0;
        in property <length> box-x: 10px;
        in property <color> box-color: #3080ff80;
        in property <string> label: "Hello";
        in property <angle> angle: 0deg;
        in property <float> fade: 0.5;
        in property <length> shadow-y: 4px;
        in property <bool> show-extra;
        in property <color> layer-child: #c04000;
        in property <image> picture;

        for i in 12: Text {
            x: 4px;
            y: 2px + i * 15px;
            text: "Static line " + i + " with some more text to fill";
            font-size: 11px;
            color: #333;
        }
        // Translucent, moving and changing colour.
        Rectangle {
            x: root.box-x;
            y: 20px;
            width: 40px;
            height: 30px;
            background: root.box-color;
            border-radius: 6px;
        }
        Rectangle {
            x: 120px;
            y: 30px;
            width: 50px;
            height: 40px;
            background: white;
            border-radius: 8px;
            drop-shadow-blur: 6px;
            drop-shadow-color: #0008;
            drop-shadow-offset-y: root.shadow-y;
        }
        Text {
            x: 130px;
            y: 95px;
            text: root.label;
            font-size: 18px;
            color: #c02020;
        }
        Rectangle {
            x: 60px;
            y: 105px;
            width: 40px;
            height: 40px;
            transform-rotation: root.angle;
            background: #20a040c0;
        }
        // An opacity layer with a child reaching out of it.
        Rectangle {
            x: 150px;
            y: 120px;
            width: 60px;
            height: 40px;
            opacity: root.fade;
            background: #8040c0;
            Rectangle {
                x: 10px;
                y: 10px;
                width: 70px;
                height: 10px;
                background: yellow;
            }
        }
        // A rounded clip, which FemtoVG draws through a layer.
        Rectangle {
            x: 10px;
            y: 150px;
            width: 50px;
            height: 24px;
            border-radius: 10px;
            clip: true;
            background: #ddd;
            Rectangle {
                x: root.box-x - 10px;
                width: 20px;
                height: 24px;
                background: #f00;
            }
        }
        // A cached layer with a child reaching out of it.
        Rectangle {
            x: 100px;
            y: 150px;
            width: 30px;
            height: 20px;
            cache-rendering-hint: true;
            background: #4080c0;
            Rectangle {
                x: 20px;
                y: 5px;
                width: 30px;
                height: 10px;
                background: root.layer-child;
            }
        }
        Image {
            x: root.box-x + 20px;
            y: 60px;
            width: 32px;
            height: 32px;
            source: root.picture;
        }
        if root.show-extra: Rectangle {
            x: 200px;
            y: 10px;
            width: 30px;
            height: 60px;
            background: #00000060;
        }
    }

    // Tetogram: Flickables scrolled over one colour and over a gradient, with a badge over one.
    export component ScrollScene inherits Window {
        background: #f4f4f0;
        in property <length> plain-y;
        in-out property <length> list-y <=> list.content-y;
        in property <bool> wallpaper;
        in property <length> badge-y: 120px;
        in property <string> label;
        in property <bool> edge-bar;
        in property <bool> layers-behind;

        Rectangle {
            x: 6px;
            y: 8.5px;
            width: 110px;
            height: 150.4px;
            background: white;
            if root.wallpaper: Rectangle {
                background: @linear-gradient(170deg, #ffffff 0%, #8899cc 100%);
            }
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
            Flickable {
                content-y: root.plain-y;
                content-height: 1200px;
                for i in 40: Rectangle {
                    x: 3px;
                    y: i * 29px + 2px;
                    width: 100px;
                    height: 26px;
                    background: Math.mod(i, 4) == 0 ? #3080ff40 : transparent;
                    border-radius: 5px;
                    Text {
                        x: 4px;
                        text: "Line " + i + (i == 5 ? root.label : "");
                        font-size: 11px;
                        color: #222;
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
            // Over the content, left of its visible area: at a scale factor of 1.25 it shares a
            // column of device pixels with it.
            if root.edge-bar: Rectangle {
                x: -4px;
                y: 30px;
                width: 3.9px;
                height: 40px;
                // Rounded: drawn anti-aliased, partly in that column.
                border-radius: 1.5px;
                background: #208020;
            }
        }
        Rectangle {
            x: 122px;
            y: 8px;
            width: 112px;
            height: 170px;
            background: #fffff8;
            list := AnchoredListView {
                stick-to-end: false;
                align-to-end: false;
                for r in 80: Rectangle {
                    height: 20px + Math.mod(r, 3) * 7px;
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

    // Tetogram: a Flickable over one colour that stays where it is, and many items that a resize
    // moves.
    export component ResizeScene inherits Window {
        background: #f4f4f0;
        in property <length> plain-y;
        for i in 150: Rectangle {
            x: root.width - 110px + Math.mod(i, 5) * 20px;
            y: Math.floor(i / 5) * 6px + 2px;
            width: 16px;
            height: 4px;
            background: hsv(Math.mod(i * 37, 360), 0.5, 0.9);
        }
        Rectangle {
            x: 6px;
            y: 8px;
            width: 110px;
            height: 150px;
            background: white;
            Flickable {
                content-y: root.plain-y;
                content-height: 1200px;
                for i in 40: Rectangle {
                    x: 3px;
                    y: i * 29px + 2px;
                    width: 100px;
                    height: 26px;
                    background: Math.mod(i, 4) == 0 ? #3080ff40 : transparent;
                    Text {
                        x: 4px;
                        text: "Line " + i;
                        font-size: 11px;
                        color: #222;
                    }
                }
            }
        }
    }

    // Tetogram: a messenger-like window for `scroll_frame_cost`: a chat list and a history of
    // wrapped messages in bubbles.
    export struct BenchMessage { text: string, time: string, out: bool }

    export component BenchScene inherits Window {
        background: #ffffff;
        in property <[BenchMessage]> messages;
        in property <int> chats;
        in property <bool> wallpaper;
        in-out property <length> history-y <=> history.content-y;

        chat-list := AnchoredListView {
            x: 0px;
            width: 360px;
            stick-to-end: false;
            align-to-end: false;
            for i in root.chats: Rectangle {
                height: 62px;
                Rectangle {
                    x: 10px; y: 7px; width: 48px; height: 48px; border-radius: 24px;
                    background: hsv(Math.mod(i * 37, 360), 0.5, 0.9);
                    Text { text: "AB"; color: white; font-size: 16px; }
                }
                Text { x: 68px; y: 9px; width: 200px; text: "Chat number " + i; font-size: 14px; font-weight: 600; overflow: elide; }
                Text { x: 68px; y: 33px; width: 240px; text: "The last message of the chat, cut short"; font-size: 13px; color: #778; overflow: elide; }
                Text { x: 300px; y: 9px; width: 50px; text: "12:34"; font-size: 11px; color: #99a; horizontal-alignment: right; }
            }
        }
        Rectangle { x: 360px; width: 1px; background: #dde; }
        Rectangle {
            x: 361px;
            width: parent.width - 361px;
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
                        Text { x: parent.width - 50px; y: parent.height - 18px; text: message.time; font-size: 11px; color: #6a8; }
                    }
                }
            }
        }
    }
}

const MAX_WIDTH: u32 = 1280;
const MAX_HEIGHT: u32 = 800;

/// What the test reads back from each presented frame.
#[derive(Default)]
struct Presented {
    pixels: Vec<u8>,
    /// `None` for a frame swapped without damage, that is all of it.
    damage: Option<Vec<DamageRect>>,
    age: u32,
}

#[derive(Default)]
struct SwapChainState {
    current: Cell<usize>,
    frames: Cell<u64>,
    /// The frame each buffer last presented.
    last_presented: RefCell<Vec<Option<u64>>>,
    /// The window size, to read that much back.
    size: Cell<(u32, u32)>,
    /// Read back only a pixel (to wait for the GPU as a swap would), for `scroll_frame_cost`.
    read_one_pixel: Cell<bool>,
    presented: RefCell<Option<Presented>>,
}

/// A swap chain of pbuffers handed out in turn, so a buffer comes back holding the frame
/// presented as many frames ago as there are buffers.
struct PbufferSwapChain {
    display: egl::display::Display,
    context: egl::context::PossiblyCurrentContext,
    surfaces: Vec<egl::surface::Surface<PbufferSurface>>,
    gl: glow::Context,
    state: Rc<SwapChainState>,
}

impl PbufferSwapChain {
    fn new(buffers: usize, state: Rc<SwapChainState>) -> Option<Self> {
        let devices = egl::device::Device::query_devices().ok()?;
        for device in devices {
            if let Some(chain) = Self::on_device(&device, buffers, state.clone()) {
                return Some(chain);
            }
        }
        None
    }

    fn on_device(
        device: &egl::device::Device,
        buffers: usize,
        state: Rc<SwapChainState>,
    ) -> Option<Self> {
        let display = unsafe { egl::display::Display::with_device(device, None) }.ok()?;
        let template = ConfigTemplateBuilder::new()
            .with_surface_type(ConfigSurfaceTypes::PBUFFER)
            .with_api(Api::GLES2)
            .with_alpha_size(8)
            .with_stencil_size(8)
            .build();
        let config = unsafe { display.find_configs(template) }.ok()?.next()?;
        let attributes = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::Gles(Some(Version::new(2, 0))))
            .build(None);
        let context = unsafe { display.create_context(&config, &attributes) }.ok()?;
        let surfaces = (0..buffers)
            .map(|_| {
                let attributes = SurfaceAttributesBuilder::<PbufferSurface>::new().build(
                    NonZeroU32::new(MAX_WIDTH).unwrap(),
                    NonZeroU32::new(MAX_HEIGHT).unwrap(),
                );
                unsafe { display.create_pbuffer_surface(&config, &attributes) }.ok()
            })
            .collect::<Option<Vec<_>>>()?;
        let context = context.make_current(&surfaces[0]).ok()?;
        let gl =
            unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) };
        *state.last_presented.borrow_mut() = vec![None; buffers];
        Some(Self { display, context, surfaces, gl, state })
    }

    fn present(&self, damage: Option<Vec<DamageRect>>) {
        let state = &self.state;
        let (width, height) = if state.read_one_pixel.get() { (1, 1) } else { state.size.get() };
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            self.gl.read_pixels(
                0,
                0,
                width as i32,
                height as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut pixels)),
            );
        }
        // GL counts rows from the bottom.
        let row = (width * 4) as usize;
        let pixels: Vec<u8> = pixels.chunks_exact(row).rev().flatten().copied().collect();

        let current = state.current.get();
        let age = self.age();
        state.last_presented.borrow_mut()[current] = Some(state.frames.get());
        state.frames.set(state.frames.get() + 1);
        state.current.set((current + 1) % self.surfaces.len());
        *state.presented.borrow_mut() = Some(Presented { pixels, damage, age });
    }

    fn age(&self) -> u32 {
        let state = &self.state;
        match state.last_presented.borrow()[state.current.get()] {
            Some(frame) => (state.frames.get() - frame) as u32,
            None => 0,
        }
    }
}

unsafe impl OpenGLInterface for PbufferSwapChain {
    fn ensure_current(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.context.make_current(&self.surfaces[self.state.current.get()])?;
        Ok(())
    }

    fn swap_buffers(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.present(None);
        Ok(())
    }

    fn swap_buffers_with_damage(
        &self,
        damage: &[DamageRect],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.present(Some(damage.to_vec()));
        Ok(())
    }

    fn buffer_age(&self) -> u32 {
        self.age()
    }

    fn resize(
        &self,
        _width: NonZeroU32,
        _height: NonZeroU32,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        Ok(())
    }

    fn get_proc_address(&self, name: &std::ffi::CStr) -> *const std::ffi::c_void {
        self.display.get_proc_address(name)
    }
}

struct TestWindow {
    window: Window,
    size: Cell<PhysicalSize>,
    renderer: FemtoVGOpenGLRenderer,
}

impl WindowAdapter for TestWindow {
    fn window(&self) -> &Window {
        &self.window
    }

    fn size(&self) -> PhysicalSize {
        self.size.get()
    }

    fn set_size(&self, size: i_slint_core::api::WindowSize) {
        self.size.set(size.to_physical(self.window.scale_factor()));
        self.window.dispatch_event(WindowEvent::Resized {
            size: size.to_logical(self.window.scale_factor()),
        });
    }

    fn renderer(&self) -> &dyn Renderer {
        &self.renderer
    }
}

/// The chain for the next window: how many buffers, and the state shared with the test.
struct NextWindow {
    buffers: usize,
    state: Rc<SwapChainState>,
}

struct TestPlatform {
    next: RefCell<Option<NextWindow>>,
    last: RefCell<Option<Rc<TestWindow>>>,
}

impl Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let next = self.next.borrow_mut().take().ok_or("no swap chain prepared")?;
        let chain =
            PbufferSwapChain::new(next.buffers, next.state).ok_or("no EGL device with pbuffers")?;
        let renderer = FemtoVGOpenGLRenderer::new(chain)?;
        let window = Rc::new_cyclic(|weak: &std::rc::Weak<TestWindow>| TestWindow {
            window: Window::new(weak.clone() as _),
            size: Cell::new(PhysicalSize::new(240, 180)),
            renderer,
        });
        *self.last.borrow_mut() = Some(window.clone());
        Ok(window)
    }
}

thread_local! {
    static PLATFORM: Rc<TestPlatformHandle> = Rc::new(TestPlatformHandle::install());
}

/// The platform is installed once per process; this keeps a way to reach it.
struct TestPlatformHandle(&'static TestPlatform);

impl TestPlatformHandle {
    fn install() -> Self {
        let platform: &'static TestPlatform = Box::leak(Box::new(TestPlatform {
            next: Default::default(),
            last: Default::default(),
        }));
        struct Forward(&'static TestPlatform);
        impl Platform for Forward {
            fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
                self.0.create_window_adapter()
            }
        }
        slint::platform::set_platform(Box::new(Forward(platform))).unwrap();
        Self(platform)
    }
}

fn picture() -> Image {
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(16, 16);
    for (i, pixel) in buffer.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i % 16) as u8, (i / 16) as u8);
        *pixel = Rgba8Pixel { r: x * 16, g: 255 - y * 16, b: 128, a: (x + y) * 8 };
    }
    Image::from_rgba8(buffer)
}

/// One change of the scene per frame. Some change nothing, some two far apart places.
fn change(scene: &Scene, window: &TestWindow, step: usize) {
    match step {
        0 => {}
        1 => scene.set_box_x(30.),
        2 => scene.set_box_color(slint::Color::from_argb_u8(200, 255, 80, 0)),
        3 => scene.set_label("Hello, world".into()),
        4 => scene.set_angle(30.),
        5 => scene.set_fade(0.9),
        6 => scene.set_shadow_y(10.),
        7 => scene.set_show_extra(true),
        8 => scene.set_layer_child(slint::Color::from_rgb_u8(0, 160, 0)),
        9 => scene.set_show_extra(false),
        10 => {
            scene.set_box_x(190.);
            scene.set_label("Hi".into());
        }
        11 => {}
        12 => scene.set_fade(0.3),
        13 => window.set_size(PhysicalSize::new(280, 200).into()),
        14 => scene.set_box_x(50.),
        15 => scene.set_angle(75.),
        16 => window.window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.5 }),
        17 => scene.set_box_x(20.),
        18 => scene.set_label("Hello again".into()),
        19 => scene.set_layer_child(slint::Color::from_rgb_u8(0, 0, 200)),
        // Two more resizes: whether the partial renderer draws them depends on how much of the
        // scene they move (the scale change above moved all of it).
        21 => window.set_size(PhysicalSize::new(260, 190).into()),
        23 => window.set_size(PhysicalSize::new(300, 210).into()),
        // Fractional positions, whose anti-aliased edges reach into the next pixel.
        n => scene.set_box_x(10.3 + (n % 7) as f32 * 9.45),
    }
}

const STEPS: usize = 30;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Notifier {
    None,
    NonDrawing,
    Drawing,
}

/// Draws [`STEPS`] frames and returns how many of them repainted only a part.
fn run(platform: &TestPlatform, buffers: usize, notifier: Notifier) -> usize {
    let state = Rc::new(SwapChainState::default());
    *platform.next.borrow_mut() = Some(NextWindow { buffers, state: state.clone() });
    let scene = Scene::new().unwrap();
    let window = platform.last.borrow().clone().unwrap();
    scene.set_picture(picture());
    window.set_size(PhysicalSize::new(240, 180).into());
    match notifier {
        Notifier::None => {}
        Notifier::NonDrawing => {
            scene.window().set_non_drawing_rendering_notifier(|_, _| {}).unwrap();
        }
        Notifier::Drawing => scene.window().set_rendering_notifier(|_, _| {}).unwrap(),
    }

    let mut partial_frames = 0;
    for step in 0..STEPS {
        change(&scene, &window, step);
        let size = window.size.get();
        state.size.set((size.width, size.height));

        window.renderer.render().unwrap();
        let presented = state.presented.borrow_mut().take().expect("a frame was presented");
        let expected = scene.window().take_snapshot().unwrap();
        assert!(state.presented.borrow().is_none(), "a snapshot must not present");

        assert_eq!((expected.width(), expected.height()), (size.width, size.height));
        let expected = expected.as_bytes();
        let mismatches = presented
            .pixels
            .chunks_exact(4)
            .zip(expected.chunks_exact(4))
            .enumerate()
            .filter(|(_, (a, b))| a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 2))
            .map(|(i, (a, b))| {
                (i as u32 % size.width, i as u32 / size.width, a.to_vec(), b.to_vec())
            })
            .collect::<Vec<_>>();
        assert!(
            mismatches.is_empty(),
            "{buffers} buffer(s), {notifier:?}, step {step} (buffer age {}, damage {:?}): \
             {} pixels differ from a full repaint (x, y, drawn, expected), first at {:?}",
            presented.age,
            presented.damage,
            mismatches.len(),
            &mismatches[..mismatches.len().min(8)],
        );

        if let Some(damage) = &presented.damage {
            let area: i64 = damage.iter().map(|r| r.width as i64 * r.height as i64).sum();
            if area * 2 < size.width as i64 * size.height as i64 {
                partial_frames += 1;
            }
        }
    }
    drop(scene);
    eprintln!("{buffers} buffer(s), {notifier:?}: {partial_frames} of {STEPS} frames in part");
    partial_frames
}

#[test]
fn partial_frames_equal_full_frames() {
    PLATFORM.with(|handle| {
        let platform = handle.0;
        // Probe for EGL first: without it there's nothing to draw on.
        let probe = PbufferSwapChain::new(1, Rc::default());
        if probe.is_none() {
            assert!(
                std::env::var_os("SLINT_TEST_REQUIRE_EGL").is_none(),
                "no EGL device with pbuffers"
            );
            eprintln!("skipped: no EGL device with pbuffers");
            return;
        }
        drop(probe);

        for buffers in 1..=3 {
            let partial = run(platform, buffers, Notifier::None);
            // Every step but the start, resize and scale change ones (and the frames after
            // them while the buffers catch up) touches little of the window.
            assert!(
                partial >= STEPS / 2,
                "{buffers} buffer(s): only {partial} of {STEPS} frames repainted in part"
            );
        }

        let partial = run(platform, 2, Notifier::NonDrawing);
        assert!(partial >= STEPS / 2, "non-drawing notifier: only {partial} partial frames");

        let partial = run(platform, 2, Notifier::Drawing);
        assert_eq!(partial, 0, "a notifier that may draw must get full frames");
    });
}

/// Draws a frame of a scene through the partial renderer and compares it with a full repaint.
/// Returns whether it moved pixels and the share of the window it repainted.
fn scroll_frame(
    window: &TestWindow,
    state: &SwapChainState,
    snapshot: &dyn Fn() -> SharedPixelBuffer<Rgba8Pixel>,
    what: &str,
) -> (bool, f32) {
    let size = window.size.get();
    state.size.set((size.width, size.height));
    window.renderer.render().unwrap();
    let (region, shift) = i_slint_core::partial_renderer::last_repaint();
    let presented = state.presented.borrow_mut().take().expect("a frame was presented");
    let expected = snapshot();
    let expected = expected.as_bytes();
    let mismatches = presented
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0)
        .enumerate()
        .filter(|(_, (a, b))| a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 2))
        .map(|(i, _)| (i as u32 % size.width, i as u32 / size.width))
        .collect::<Vec<_>>();
    assert!(
        mismatches.is_empty(),
        "{what} (buffer age {}, damage {:?}): {} pixels differ from a full repaint, first at {:?}",
        presented.age,
        presented.damage,
        mismatches.len(),
        &mismatches[..mismatches.len().min(8)],
    );
    let scale = window.window.scale_factor();
    let area: f32 = region.iter().map(|b| b.area()).sum::<f32>() * scale * scale;
    (shift.is_some(), area / (size.width * size.height) as f32)
}

#[test]
fn scrolled_frames_equal_full_frames() {
    PLATFORM.with(|handle| {
        let platform = handle.0;
        if PbufferSwapChain::new(1, Rc::default()).is_none() {
            assert!(
                std::env::var_os("SLINT_TEST_REQUIRE_EGL").is_none(),
                "no EGL device with pbuffers"
            );
            eprintln!("skipped: no EGL device with pbuffers");
            return;
        }
        for buffers in 1..=3 {
            let state = Rc::new(SwapChainState::default());
            *platform.next.borrow_mut() = Some(NextWindow { buffers, state: state.clone() });
            let scene = ScrollScene::new().unwrap();
            let window = platform.last.borrow().clone().unwrap();
            window.set_size(PhysicalSize::new(240, 190).into());
            let snapshot = || scene.window().take_snapshot().unwrap();
            let frame = |what: &str| scroll_frame(&window, &state, &snapshot, what);
            let mut moved_frames = 0;
            // Only a scroll: the strip it uncovers (and the scroll bar of the list) is repainted,
            // much less than the visible area (36% and 37% of the window). With more changes
            // the region (of three rectangles at most) may grow to cover their bounds.
            let mut count = |(moved, share): (bool, f32), what: &str, only_scroll: bool| {
                if moved {
                    moved_frames += 1;
                    if only_scroll {
                        assert!(share < 0.2, "{buffers} buffer(s), {what}: repainted {share}");
                    }
                }
                moved
            };

            frame("first frame");
            frame("second frame");
            for (step, y) in [-10., -3., -31., -45., -50.].into_iter().enumerate() {
                scene.set_plain_y(y);
                if step == 2 {
                    scene.set_label(" changed".into());
                }
                if step == 3 {
                    scene.set_badge_y(100.);
                }
                let what = format!("plain step {step}");
                let result = frame(&what);
                count(result, &what, step < 2 || step == 4);
            }
            scene.set_plain_y(-50.5);
            assert!(!frame("half a pixel").0);
            for (step, y) in [-20., -33., -90., -60., -61.].into_iter().enumerate() {
                scene.set_list_y(y);
                let what = format!("list step {step}");
                let result = frame(&what);
                count(result, &what, true);
            }
            scene.set_wallpaper(true);
            frame("wallpaper shown");
            scene.set_plain_y(-80.5);
            assert!(!frame("over a gradient").0, "a scroll over a gradient can't move pixels");
            scene.set_plain_y(-90.5);
            frame("over a gradient again");
            window.window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.25 });
            frame("scale factor 1.25");
            scene.set_wallpaper(false);
            frame("wallpaper hidden");
            for (step, y) in [-100., -104., -96.8, -88.8].into_iter().enumerate() {
                scene.set_list_y(y);
                let what = format!("list at 1.25, step {step}");
                let result = frame(&what);
                count(result, &what, true);
            }
            // Something over the content in a column of device pixels that the edge of its
            // visible area cuts.
            // The badge out of the way: what's repainted is the strips the scrolls uncover.
            scene.set_badge_y(200.);
            scene.set_edge_bar(true);
            frame("edge bar shown");
            for (step, y) in [-100., -108., -92.].into_iter().enumerate() {
                scene.set_plain_y(y);
                let what = format!("plain at 1.25 by the edge bar, step {step}");
                let result = frame(&what);
                count(result, &what, false);
            }
            scene.set_edge_bar(false);
            window.window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1. });
            frame("scale factor 1");
            // Layers drawn behind the content, past the partial renderer.
            scene.set_layers_behind(true);
            frame("layers behind shown");
            for (step, y) in [-60., -64., -52.].into_iter().enumerate() {
                scene.set_plain_y(y);
                frame(&format!("plain over layers, step {step}"));
            }
            scene.set_layers_behind(false);
            frame("layers behind hidden");
            scene.set_plain_y(-48.);
            assert!(frame("plain without layers").0, "{buffers} buffer(s): moved without layers");
            eprintln!("{buffers} buffer(s): {moved_frames} scroll frames moved pixels");
            assert!(
                moved_frames >= 10,
                "{buffers} buffer(s): only {moved_frames} frames moved pixels"
            );
        }
    });
}

/// A frame after a resize drawn without the partial renderer (one that moves most of the
/// items, once the partial renderer found that it doesn't pay) must not be drawn in part from
/// what the partial renderer knew before it, nor move pixels by a scroll it didn't see.
#[test]
fn frames_after_an_untracked_resize_equal_full_frames() {
    PLATFORM.with(|handle| {
        let platform = handle.0;
        if PbufferSwapChain::new(1, Rc::default()).is_none() {
            assert!(
                std::env::var_os("SLINT_TEST_REQUIRE_EGL").is_none(),
                "no EGL device with pbuffers"
            );
            eprintln!("skipped: no EGL device with pbuffers");
            return;
        }
        for buffers in 1..=3 {
            let state = Rc::new(SwapChainState::default());
            *platform.next.borrow_mut() = Some(NextWindow { buffers, state: state.clone() });
            let scene = ResizeScene::new().unwrap();
            let window = platform.last.borrow().clone().unwrap();
            window.set_size(PhysicalSize::new(240, 190).into());
            let snapshot = || scene.window().take_snapshot().unwrap();
            let frame = |what: &str| scroll_frame(&window, &state, &snapshot, what);
            frame("first frame");
            frame("second frame");
            // Moves most items: the next resize is drawn without the partial renderer.
            window.set_size(PhysicalSize::new(250, 190).into());
            frame("tracked resize");
            frame("after the tracked resize");
            // Twice the scale factor and twice the size: the same logical size, the root item
            // and the Flickable where they were.
            window.window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 2. });
            window.set_size(PhysicalSize::new(500, 380).into());
            scene.set_plain_y(-10.);
            frame("untracked resize with a scroll");
            scene.set_plain_y(-20.);
            frame("scroll after the untracked resize");
            scene.set_plain_y(-30.);
            frame("scroll after that");
            scene.set_plain_y(-26.);
            assert!(frame("scroll back").0, "{buffers} buffer(s): scrolls move pixels again");
            // A change drawn only in an untracked frame and taken back in the next one: a back
            // buffer that holds the untracked frame misses that change.
            window.window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1. });
            window.set_size(PhysicalSize::new(250, 190).into());
            scene.set_plain_y(-40.);
            frame("untracked resize with another scroll");
            scene.set_plain_y(-26.);
            frame("the scroll taken back");
            frame("nothing changed");
            frame("nothing changed again");
        }
    });
}

/// The CPU time of the frames of a scroll through a long history over one colour (and with
/// `BENCH_WALLPAPER=1` over a gradient), at 1280×800 with a swap chain of `BENCH_BUFFERS`
/// (default 3) buffers. Compare with `SLINT_SCROLL_SHIFT=0` (the frame store without moving
/// pixels) and `SLINT_FEMTOVG_FRAME_STORE=0` (as before: no store, no moved pixels):
/// `cargo test -p i-slint-renderer-femtovg --release --test partial_rendering -- --ignored --nocapture`
#[test]
#[ignore]
fn scroll_frame_cost() {
    PLATFORM.with(|handle| {
        let platform = handle.0;
        let buffers = std::env::var("BENCH_BUFFERS").ok().and_then(|b| b.parse().ok()).unwrap_or(3);
        let state = Rc::new(SwapChainState::default());
        state.read_one_pixel.set(true);
        *platform.next.borrow_mut() = Some(NextWindow { buffers, state: state.clone() });
        let scene = BenchScene::new().unwrap();
        let window = platform.last.borrow().clone().unwrap();
        window.set_size(PhysicalSize::new(MAX_WIDTH, MAX_HEIGHT).into());
        state.size.set((MAX_WIDTH, MAX_HEIGHT));
        scene.set_wallpaper(std::env::var_os("BENCH_WALLPAPER").is_some());
        scene.set_chats(300);
        let words = [
            "lorem",
            "ipsum",
            "dolor",
            "sit",
            "amet",
            "consectetur",
            "adipiscing",
            "elit",
            "sed",
            "do",
        ];
        let messages: Vec<BenchMessage> = (0..300)
            .map(|i: usize| BenchMessage {
                text: (0..(5 + i * 7 % 40))
                    .map(|w| words[(i + w * 3) % words.len()])
                    .collect::<Vec<_>>()
                    .join(" ")
                    .into(),
                time: format!("{:02}:{:02}", i / 60 % 24, i % 60).into(),
                out: i.is_multiple_of(3),
            })
            .collect();
        scene.set_messages(Rc::new(slint::VecModel::from(messages)).into());
        let cpu_ns = || -> u64 {
            std::fs::read_to_string("/proc/thread-self/schedstat")
                .ok()
                .and_then(|s| s.split_whitespace().next().and_then(|n| n.parse().ok()))
                .unwrap_or(0)
        };
        let mut y = -2000.;
        scene.set_history_y(y);
        for _ in 0..30 {
            window.renderer.render().unwrap();
        }
        let frames = 600;
        let (mut moved, mut share, mut visited) = (0, 0., 0);
        let cpu = cpu_ns();
        let wall = std::time::Instant::now();
        for frame in 0..frames {
            // 4 px a frame, down and back up.
            y += if frame / 150 % 2 == 0 { -4. } else { 4. };
            scene.set_history_y(y);
            window.renderer.render().unwrap();
            let (region, shift) = i_slint_core::partial_renderer::last_repaint();
            moved += shift.is_some() as u32;
            share += region.iter().map(|b| b.area()).sum::<f32>() / (MAX_WIDTH * MAX_HEIGHT) as f32;
            visited += i_slint_core::partial_renderer::last_visited_items();
        }
        let cpu = (cpu_ns() - cpu) as f64 / frames as f64 / 1e6;
        let wall = wall.elapsed().as_secs_f64() * 1e3 / frames as f64;
        eprintln!(
            "scroll, {buffers} buffer(s){}: {cpu:.3} ms CPU / {wall:.3} ms wall per frame, \
             {moved} of {frames} frames moved pixels, {:.1}% repainted, {} items visited per frame",
            if std::env::var_os("BENCH_WALLPAPER").is_some() { ", over a gradient" } else { "" },
            share * 100. / frames as f32,
            visited / frames,
        );
    });
}
