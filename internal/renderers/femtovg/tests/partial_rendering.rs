// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Partial repainting with OpenGL: every frame drawn into a back buffer that still holds an
//! earlier frame (as a swap chain of one, two or three buffers hands them out) must equal the
//! same frame drawn from scratch, which `take_snapshot` draws offscreen.
//!
//! The buffers are EGL pbuffers on an EGL device (Mesa's surfaceless platform, no window
//! system). Without one the test passes without drawing, unless `SLINT_TEST_REQUIRE_EGL` is set.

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
}

const MAX_WIDTH: u32 = 320;
const MAX_HEIGHT: u32 = 240;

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
        let (width, height) = state.size.get();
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
            .map(|(i, _)| (i as u32 % size.width, i as u32 / size.width))
            .collect::<Vec<_>>();
        assert!(
            mismatches.is_empty(),
            "{buffers} buffer(s), {notifier:?}, step {step} (buffer age {}, damage {:?}): \
             {} pixels differ from a full repaint, first at {:?}",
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
