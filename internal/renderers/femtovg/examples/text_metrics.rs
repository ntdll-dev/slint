// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tetogram: how FemtoVG draws a line of `StyledText`, measured for a comparison with Telegram
//! Desktop (FreeType through cairo, `hintslight`, grayscale antialiasing).
//!
//! Draws one line of black text on white offscreen with the fonts of a directory only (FemtoVG
//! on an EGL pbuffer, as the partial rendering test, or the software renderer), saves it, and
//! prints for it and for every other image given: the pixels that are fully covered (0), nearly
//! (<= 25), the ink (the sum of the coverage), the width and the rows the ink takes, the ink of
//! each row, and how much the other image differs from it.
//!
//! ```sh
//! cargo run -p i-slint-renderer-femtovg --features opengl --example text_metrics -- \
//!     --font-dir DIR [--renderer femtovg|software] [--mono FILE] [--size 13] \
//!     [--line-height 18] [--text TEXT] [--out FILE.png] [OTHER.png ...]
//! ```
//!
//! The image is 528x26 with the text at (4, 4), as `pango-view --margin=4` draws it, so an image
//! drawn by `pango-view --font="Open Sans 13px" --hinting=slight --antialias=gray` compares
//! directly. FemtoVG always hints the glyph outlines (swash); for the software renderer,
//! `SLINT_SOFTWARE_GLYPH_HINTING=0` turns the hinting off.

#[cfg(all(feature = "opengl", target_os = "linux"))]
fn main() {
    imp::main();
}

#[cfg(not(all(feature = "opengl", target_os = "linux")))]
fn main() {
    eprintln!("text_metrics needs the opengl feature on Linux");
}

#[cfg(all(feature = "opengl", target_os = "linux"))]
mod imp {
    use std::cell::Cell;
    use std::num::NonZeroU32;
    use std::rc::Rc;

    use glutin::api::egl;
    use glutin::config::{Api, ConfigSurfaceTypes, ConfigTemplateBuilder};
    use glutin::context::{ContextApi, ContextAttributesBuilder, Version};
    use glutin::prelude::*;
    use glutin::surface::{PbufferSurface, SurfaceAttributesBuilder};
    use i_slint_common::sharedfontique::fontique;
    use i_slint_core::api::{PhysicalSize, Window};
    use i_slint_core::platform::{Platform, PlatformError};
    use i_slint_core::renderer::Renderer;
    use i_slint_core::window::WindowAdapter;
    use i_slint_renderer_femtovg::FemtoVGOpenGLRenderer;
    use i_slint_renderer_femtovg::opengl::OpenGLInterface;
    use slint::ComponentHandle;

    slint::slint! {
        #[edition = "1.19"]
        export component Line inherits Window {
            in property <styled-text> line;
            in property <length> size: 13px;
            in property <length> line-height;
            background: white;
            width: 528px;
            height: 26px;
            StyledText {
                x: 4px;
                y: 4px;
                width: 520px;
                wrap: no-wrap;
                default-font-family: "Open Sans";
                default-font-size: root.size;
                default-color: black;
                line-height: root.line-height;
                text: root.line;
            }
        }
    }

    const WIDTH: u32 = 528;
    const HEIGHT: u32 = 26;

    struct Pbuffer {
        display: egl::display::Display,
        context: egl::context::PossiblyCurrentContext,
        surface: egl::surface::Surface<PbufferSurface>,
    }

    impl Pbuffer {
        fn new() -> Option<Self> {
            egl::device::Device::query_devices().ok()?.find_map(|device| Self::on_device(&device))
        }

        fn on_device(device: &egl::device::Device) -> Option<Self> {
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
            let attributes = SurfaceAttributesBuilder::<PbufferSurface>::new()
                .build(NonZeroU32::new(WIDTH).unwrap(), NonZeroU32::new(HEIGHT).unwrap());
            let surface = unsafe { display.create_pbuffer_surface(&config, &attributes) }.ok()?;
            let context = context.make_current(&surface).ok()?;
            Some(Self { display, context, surface })
        }
    }

    unsafe impl OpenGLInterface for Pbuffer {
        fn ensure_current(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
            self.context.make_current(&self.surface)?;
            Ok(())
        }

        fn swap_buffers(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
            Ok(())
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

    struct OffscreenWindow {
        window: Window,
        size: Cell<PhysicalSize>,
        renderer: FemtoVGOpenGLRenderer,
    }

    impl WindowAdapter for OffscreenWindow {
        fn window(&self) -> &Window {
            &self.window
        }

        fn size(&self) -> PhysicalSize {
            self.size.get()
        }

        fn renderer(&self) -> &dyn Renderer {
            &self.renderer
        }
    }

    struct OffscreenPlatform {
        software: bool,
    }

    impl Platform for OffscreenPlatform {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            if self.software {
                let window = i_slint_renderer_software::MinimalSoftwareWindow::new(
                    i_slint_renderer_software::RepaintBufferType::NewBuffer,
                );
                window.set_size(PhysicalSize::new(WIDTH, HEIGHT));
                return Ok(window);
            }
            let renderer =
                FemtoVGOpenGLRenderer::new(Pbuffer::new().ok_or("no EGL device with pbuffers")?)?;
            Ok(Rc::new_cyclic(|weak: &std::rc::Weak<OffscreenWindow>| OffscreenWindow {
                window: Window::new(weak.clone() as _),
                size: Cell::new(PhysicalSize::new(WIDTH, HEIGHT)),
                renderer,
            }))
        }
    }

    /// Only the fonts given, so that "Open Sans" is the file asked for and not a system one.
    fn use_fonts(dir: &std::path::Path, mono: Option<&std::path::Path>) {
        i_slint_core::with_existing_context(|ctx| {
            let mut font_context = ctx.font_context().borrow_mut();
            font_context.collection = fontique::Collection::new(fontique::CollectionOptions {
                shared: true,
                system_fonts: false,
            });
            font_context.source_cache = fontique::SourceCache::new_shared();
            font_context.clear_registered_static_fonts();
            let mut register = |path: &std::path::Path| {
                let data = std::fs::read(path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
                font_context
                    .collection
                    .register_fonts(fontique::Blob::new(std::sync::Arc::new(data)), None)
            };
            let mut entries: Vec<_> = std::fs::read_dir(dir)
                .expect("the font directory")
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "ttf" || ext == "otf"))
                .collect();
            entries.sort();
            let mut families = Vec::new();
            for path in &entries {
                families.extend(register(path).into_iter().map(|(id, _)| id));
            }
            let mono_families: Vec<_> = mono
                .map(|path| register(path).into_iter().map(|(id, _)| id).collect())
                .unwrap_or_default();
            font_context
                .collection
                .set_generic_families(fontique::GenericFamily::SansSerif, families.iter().copied());
            font_context.collection.set_generic_families(
                fontique::GenericFamily::Monospace,
                mono_families.iter().chain(&families).copied(),
            );
        })
        .expect("the platform is set");
    }

    /// Gray levels (0 ink .. 255 paper) of an RGBA image, row by row.
    fn gray(width: u32, height: u32, rgba: &[u8]) -> Vec<Vec<u8>> {
        (0..height as usize)
            .map(|y| {
                (0..width as usize)
                    .map(|x| {
                        let p = &rgba[(y * width as usize + x) * 4..][..3];
                        ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8
                    })
                    .collect()
            })
            .collect()
    }

    fn report(name: &str, rows: &[Vec<u8>]) {
        let pixels = || rows.iter().flatten();
        let full = pixels().filter(|&&v| v == 0).count();
        let near = pixels().filter(|&&v| v <= 25).count();
        let ink: f32 = pixels().map(|&v| (255 - v) as f32 / 255.).sum();
        let width = rows.first().map_or(0, |row| row.len());
        let inked = |v: &u8| *v < 250;
        let columns: Vec<_> =
            (0..width).filter(|&x| rows.iter().any(|row| inked(&row[x]))).collect();
        let ink_rows: Vec<_> = (0..rows.len()).filter(|&y| rows[y].iter().any(inked)).collect();
        let profile: Vec<_> = ink_rows
            .iter()
            .map(|&y| {
                format!("{:.0}", rows[y].iter().map(|&v| (255 - v) as f32 / 255.).sum::<f32>())
            })
            .collect();
        match (columns.first(), columns.last(), ink_rows.first(), ink_rows.last()) {
            (Some(left), Some(right), Some(top), Some(bottom)) => println!(
                "{name}: full {full}, <=25 {near}, ink {ink:.1}, width {} (x {left}..={right}), \
                 rows {top}..={bottom}, ink per row [{}]",
                right - left + 1,
                profile.join(" ")
            ),
            _ => println!("{name}: no ink"),
        }
    }

    pub fn main() {
        let mut args = std::env::args().skip(1);
        let (mut font_dir, mut mono, mut out, mut others) = (None, None, None, Vec::new());
        let mut text = String::from(
            "The quick brown fox jumps over the lazy dog. Съешь же ещё этих мягких булок 0123",
        );
        let (mut size, mut line_height) = (13., 0.);
        let mut software = false;
        while let Some(arg) = args.next() {
            let mut value = || args.next().unwrap_or_else(|| panic!("{arg} needs a value"));
            match arg.as_str() {
                "--font-dir" => font_dir = Some(std::path::PathBuf::from(value())),
                "--mono" => mono = Some(std::path::PathBuf::from(value())),
                "--out" => out = Some(value()),
                "--renderer" => {
                    software = match value().as_str() {
                        "software" => true,
                        "femtovg" => false,
                        other => panic!("unknown renderer {other}"),
                    }
                }
                "--text" => text = value(),
                "--size" => size = value().parse().expect("a size in pixels"),
                "--line-height" => line_height = value().parse().expect("a height in pixels"),
                _ => others.push(arg),
            }
        }
        let font_dir = font_dir.expect("--font-dir DIR with the fonts to draw with");

        slint::platform::set_platform(Box::new(OffscreenPlatform { software })).unwrap();
        let line = Line::new().unwrap();
        use_fonts(&font_dir, mono.as_deref());
        line.set_line(slint::StyledText::from_markdown(&text).expect("markdown"));
        line.set_size(size);
        line.set_line_height(line_height);
        line.show().unwrap();
        let snapshot = line.window().take_snapshot().unwrap();
        let rows = gray(snapshot.width(), snapshot.height(), snapshot.as_bytes());
        let name = if software {
            let hinting = std::env::var("SLINT_SOFTWARE_GLYPH_HINTING");
            format!(
                "software (SLINT_SOFTWARE_GLYPH_HINTING {})",
                hinting.as_deref().unwrap_or("unset")
            )
        } else {
            "femtovg".into()
        };
        report(&name, &rows);
        if let Some(out) = out {
            let mut image = image::RgbaImage::new(snapshot.width(), snapshot.height());
            image.copy_from_slice(snapshot.as_bytes());
            image.save(&out).unwrap();
        }
        for other in others {
            let image = image::open(&other).unwrap_or_else(|e| panic!("{other}: {e}")).to_rgba8();
            let other_rows = gray(image.width(), image.height(), image.as_raw());
            report(&other, &other_rows);
            if (image.width(), image.height()) == (snapshot.width(), snapshot.height()) {
                let diff: Vec<u32> = rows
                    .iter()
                    .flatten()
                    .zip(other_rows.iter().flatten())
                    .map(|(a, b)| a.abs_diff(*b) as u32)
                    .collect();
                println!(
                    "  differs from the line drawn: mean {:.2} per pixel, {} pixels by more than 64",
                    diff.iter().sum::<u32>() as f32 / diff.len() as f32,
                    diff.iter().filter(|&&d| d > 64).count()
                );
            }
        }
    }
}
