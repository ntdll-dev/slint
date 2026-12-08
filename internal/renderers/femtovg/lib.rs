// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

#![doc = include_str!("README.md")]
#![doc(html_logo_url = "https://slint.dev/logo/slint-logo-square-light.svg")]
#![cfg_attr(slint_nightly_test, feature(non_exhaustive_omitted_patterns_lint))]
#![cfg_attr(slint_nightly_test, warn(non_exhaustive_omitted_patterns))]

use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::pin::Pin;
use std::rc::{Rc, Weak};

use i_slint_core::Brush;
use i_slint_core::api::{RenderingNotifier, RenderingState, SetRenderingNotifierError};
use i_slint_core::graphics::SharedPixelBuffer;
use i_slint_core::graphics::{BorderRadius, Rgba8Pixel};
use i_slint_core::graphics::{euclid, rendering_metrics_collector::RenderingMetricsCollector};
use i_slint_core::item_rendering::ItemRenderer;
use i_slint_core::item_tree::ItemTreeWeak;
use i_slint_core::lengths::{LogicalRect, PhysicalPx, ScaleFactor};
use i_slint_core::partial_renderer::{DirtyRegion, PartialRenderingState};
use i_slint_core::platform::PlatformError;
use i_slint_core::renderer::{DrawOutcome, RendererSealed};
use i_slint_core::textlayout::sharedparley;
use i_slint_core::window::{WindowAdapter, WindowInner};
use images::TextureImporter;

type PhysicalLength = euclid::Length<f32, PhysicalPx>;
type PhysicalRect = euclid::Rect<f32, PhysicalPx>;
type PhysicalSize = euclid::Size2D<f32, PhysicalPx>;
type PhysicalPoint = euclid::Point2D<f32, PhysicalPx>;
type PhysicalBorderRadius = BorderRadius<f32, PhysicalPx>;

use self::itemrenderer::CanvasRc;

mod font_cache;
mod images;
mod itemrenderer;
#[cfg(feature = "opengl")]
pub mod opengl;
mod partial;
#[cfg(feature = "wgpu-30")]
pub mod wgpu;
#[cfg(feature = "wgpu-30")]
pub use wgpu::{FemtoVGWGPURenderer, FemtoVGWGPURendererExt};

pub trait WindowSurface<R: femtovg::Renderer> {
    fn render_output(&self) -> impl Into<R::RenderOutput>;
    /// Return [`femtovg::RenderTarget::Image`] to redirect the frame when
    /// [`Self::render_output`] cannot select an offscreen target, as for OpenGL, which
    /// renders into whatever framebuffer is bound.
    fn initial_render_target(&self) -> femtovg::RenderTarget {
        femtovg::RenderTarget::Screen
    }
}

/// Call after every [`femtovg::Canvas::set_size`], which queues a `SetRenderTarget(Screen)` of
/// its own without updating the cached target. [`femtovg::Canvas::set_render_target`] does
/// nothing when the target matches that cache, so switch through `Screen` to force the frame's
/// target to be queued again.
fn select_render_target<R: femtovg::Renderer>(
    canvas: &mut femtovg::Canvas<R>,
    target: femtovg::RenderTarget,
) {
    if target != femtovg::RenderTarget::Screen {
        canvas.set_render_target(femtovg::RenderTarget::Screen);
        canvas.set_render_target(target);
    }
}

/// A rectangle of a frame in device pixels, with the origin at the top left, for telling the
/// windowing system which parts of a frame changed, see
/// [`opengl::OpenGLInterface::swap_buffers_with_damage`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DamageRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Result of [`GraphicsBackend::begin_surface_rendering`]. `Skipped` carries the reason,
/// which propagates to the caller so it can decide whether to re-arm a redraw.
pub enum BeginRendering<S> {
    Acquired(S),
    /// Always [`DrawOutcome::Occluded`] or [`DrawOutcome::Timeout`].
    Skipped(DrawOutcome),
}

pub trait GraphicsBackend {
    type Renderer: femtovg::Renderer + TextureImporter;
    type WindowSurface: WindowSurface<Self::Renderer>;
    const NAME: &'static str;
    fn new_suspended() -> Self;
    fn clear_graphics_context(&self);
    fn begin_surface_rendering(
        &self,
    ) -> Result<BeginRendering<Self::WindowSurface>, Box<dyn std::error::Error + Send + Sync>>;
    fn submit_commands(&self, commands: <Self::Renderer as femtovg::Renderer>::CommandBuffer);
    fn present_surface(
        &self,
        surface: Self::WindowSurface,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>>;
    /// Whether [`Self::buffer_age`] may report anything but 0, which is when the renderer keeps
    /// track of what changes from frame to frame.
    fn supports_buffer_age(&self) -> bool {
        false
    }
    /// The age of the back buffer of `surface`, see
    /// [`opengl::OpenGLInterface::buffer_age`]; 0 if unknown.
    fn buffer_age(&self, _surface: &Self::WindowSurface) -> u32 {
        0
    }
    /// Like [`Self::present_surface`], telling the windowing system which parts changed since
    /// the previous frame (empty for all of it).
    fn present_surface_with_damage(
        &self,
        surface: Self::WindowSurface,
        _damage: &[DamageRect],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.present_surface(surface)
    }
    fn with_graphics_api<R>(
        &self,
        callback: impl FnOnce(Option<i_slint_core::api::GraphicsAPI<'_>>) -> R,
    ) -> Result<R, i_slint_core::platform::PlatformError>;
    /// This function is called by the renderers when the surface needs to be resized, typically
    /// in response to the windowing system notifying of a change in the window system.
    /// For most implementations this is a no-op, with the exception for wayland for example.
    fn resize(
        &self,
        width: NonZeroU32,
        height: NonZeroU32,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>>;

    /// Redirect the full frame drawn by `render` offscreen and read back its pixels, using
    /// `canvas` if this backend reads back through it. `width` and `height` are the window
    /// size, guaranteed non-zero by the caller.
    /// Return `None` if this backend does not support `take_snapshot`.
    fn take_snapshot_pixels(
        &self,
        _canvas: Option<CanvasRc<Self::Renderer>>,
        _width: u32,
        _height: u32,
        _render: &dyn Fn() -> Result<(), PlatformError>,
    ) -> Option<Result<SharedPixelBuffer<Rgba8Pixel>, PlatformError>> {
        None
    }
}

impl<R: femtovg::Renderer + TextureImporter> partial::StoreTexture for images::Texture<R> {
    fn image_id(&self) -> femtovg::ImageId {
        self.id
    }
}

/// Tetogram: a texture of `width` × `height` for the frame store, or `None` when the GPU can't
/// make one so large (the frame is drawn straight into the window then).
fn store_texture<R: femtovg::Renderer + TextureImporter>(
    canvas: &CanvasRc<R>,
    width: u32,
    height: u32,
) -> Option<Rc<images::Texture<R>>> {
    let max = femtovg::Renderer::max_texture_size(canvas.borrow().renderer());
    if !partial::fits_texture(width, height, max) {
        return None;
    }
    images::Texture::new_empty_on_gpu(canvas, width, height)
}

/// Use the FemtoVG renderer when implementing a custom Slint platform where you deliver events to
/// Slint and want the scene to be rendered using OpenGL. The rendering is done using the [FemtoVG](https://github.com/femtovg/femtovg)
/// library.
pub struct FemtoVGRenderer<B: GraphicsBackend> {
    maybe_window_adapter: RefCell<Option<Weak<dyn WindowAdapter>>>,
    rendering_notifier: RefCell<Option<Box<dyn RenderingNotifier>>>,
    /// Whether the notifier may draw, see [`RenderingNotifier::may_draw`].
    rendering_notifier_may_draw: Cell<bool>,
    canvas: RefCell<Option<CanvasRc<B::Renderer>>>,
    graphics_cache: itemrenderer::ItemGraphicsCache<B::Renderer>,
    layer_cache: itemrenderer::LayerCache<B::Renderer>,
    texture_cache: RefCell<images::TextureCache<B::Renderer>>,
    box_shadow_cache: itemrenderer::FemtovgBoxShadowCache<B::Renderer>,
    text_layout_cache: sharedparley::TextLayoutCache,
    rendering_metrics_collector: RefCell<Option<Rc<RenderingMetricsCollector>>>,
    rendering_first_time: Cell<bool>,
    /// What changed in the items since the previous frame, for repainting only that. `None`
    /// when partial repainting is off (`SLINT_FEMTOVG_PARTIAL=0`) or the backend can't tell
    /// what its back buffers hold.
    partial_rendering_state: Option<PartialRenderingState>,
    damage_history: RefCell<partial::DamageHistory>,
    /// The surface size and scale factor of the last frame presented: a change repaints all.
    last_frame_geometry: Cell<Option<(i_slint_core::api::PhysicalSize, f32)>>,
    /// Whether the frames of a resize go through the partial renderer, see
    /// [`partial::ResizeTracking`].
    resize_tracking: Cell<partial::ResizeTracking>,
    partial_debug: partial::DebugMode,
    frame_count: Cell<u32>,
    /// Tetogram: the frame as drawn, kept in a texture of the window's size, see
    /// [`partial::FrameStore`]. Frames repainted in part draw into it, and what changed (and
    /// what the back buffer misses) is copied to the window.
    frame_store: RefCell<partial::FrameStore<images::Texture<B::Renderer>>>,
    /// Tetogram: the last frame was drawn without the partial renderer, whose cache doesn't
    /// know it: the next frame is drawn whole through it.
    untracked_frame: Cell<bool>,
    // Last field, so that it's dropped last and for example the OpenGL context exists and is current when destroying the FemtoVG canvas
    graphics_backend: B,
}

impl<B: GraphicsBackend> FemtoVGRenderer<B> {
    fn new_with_backend(graphics_backend: B) -> Self {
        let partial_rendering_state = (graphics_backend.supports_buffer_age()
            && partial::enabled_from_env())
        .then(PartialRenderingState::default);
        Self {
            maybe_window_adapter: Default::default(),
            rendering_notifier: Default::default(),
            rendering_notifier_may_draw: Cell::new(false),
            canvas: RefCell::new(None),
            graphics_cache: Default::default(),
            layer_cache: Default::default(),
            texture_cache: Default::default(),
            box_shadow_cache: Default::default(),
            text_layout_cache: Default::default(),
            rendering_metrics_collector: Default::default(),
            rendering_first_time: Cell::new(true),
            partial_rendering_state,
            damage_history: Default::default(),
            last_frame_geometry: Cell::new(None),
            resize_tracking: Default::default(),
            partial_debug: partial::DebugMode::from_env(),
            frame_count: Cell::new(0),
            frame_store: Default::default(),
            untracked_frame: Cell::new(false),
            graphics_backend,
        }
    }

    #[cfg(feature = "wgpu-30")]
    pub(crate) fn new_internal(graphics_backend: B) -> Self {
        Self::new_with_backend(graphics_backend)
    }

    /// Render the scene using OpenGL.
    pub fn render(&self) -> Result<(), i_slint_core::platform::PlatformError> {
        self.internal_render_transformed(0., (0., 0.), self.window_adapter()?.window().size())
            .map(|_| ())
    }

    fn can_draw(&self, window_size: i_slint_core::api::PhysicalSize) -> bool {
        window_size.width > 0 && window_size.height > 0 && self.canvas.borrow().is_some()
    }

    fn internal_render_transformed(
        &self,
        rotation_angle_degrees: f32,
        translation: (f32, f32),
        surface_size: i_slint_core::api::PhysicalSize,
    ) -> Result<DrawOutcome, i_slint_core::platform::PlatformError> {
        let surface = match self.graphics_backend.begin_surface_rendering()? {
            BeginRendering::Acquired(s) => s,
            BeginRendering::Skipped(outcome) => return Ok(outcome),
        };
        let render_target = surface.initial_render_target();

        if self.rendering_first_time.take() {
            *self.rendering_metrics_collector.borrow_mut() = RenderingMetricsCollector::new(
                &format!("FemtoVG renderer with {} backend", B::NAME),
            );

            if let Some(callback) = self.rendering_notifier.borrow_mut().as_mut() {
                self.with_graphics_api(|api| {
                    callback.notify(RenderingState::RenderingSetup, &api)
                })?;
            }
        }

        let window_adapter = self.window_adapter()?;
        let window = window_adapter.window();
        let window_size = window.size();

        if !self.can_draw(window_size) {
            return Ok(DrawOutcome::Success);
        }

        let window_inner = WindowInner::from_pub(window);
        let scale = window_inner.scale_factor().ceil();
        let scale_factor = ScaleFactor::new(window_inner.scale_factor());

        // An offscreen snapshot target holds no earlier frame to repaint in part, and isn't
        // presented: it neither uses nor advances the frame history.
        let partial_state = self
            .partial_rendering_state
            .as_ref()
            .filter(|_| render_target == femtovg::RenderTarget::Screen);
        // After a resize or with a drawing notifier, nothing is known about the difference with
        // the frame before: the whole frame is drawn, and the buffer's age doesn't matter.
        let (can_repaint_part, track_resize, resized) = match partial_state {
            Some(_)
                if rotation_angle_degrees == 0.
                    && translation == (0., 0.)
                    && !self.rendering_notifier_may_draw.get() =>
            {
                let geometry = (surface_size, window_inner.scale_factor());
                let same_geometry =
                    self.last_frame_geometry.replace(Some(geometry)) == Some(geometry);
                // A frame of a resize is drawn through the partial renderer only when that pays,
                // see `partial::ResizeTracking`.
                let track = !same_geometry && self.resize_tracking.get().tracks();
                (same_geometry, track, !same_geometry)
            }
            Some(_) => {
                self.last_frame_geometry.set(Some((surface_size, window_inner.scale_factor())));
                (false, false, false)
            }
            None => (false, false, false),
        };
        let buffer_age =
            if can_repaint_part { self.graphics_backend.buffer_age(&surface) } else { 0 };
        // `None` damages the whole frame.
        let mut damage: Option<Vec<DamageRect>> = None;
        let mut history_pushed = false;

        // Tetogram: the frame is drawn into the frame store, which always holds the previous
        // frame (unlike a back buffer of any age), and copied to the window: what the back
        // buffer misses costs a copy instead of drawing it again, and a scroll can move the
        // pixels drawn already. Not with a notifier that draws (it draws into the window
        // before the frame) or a rotated target. Frames of a resize go through it too (made
        // anew at each size): drawn into a texture, an edge through pixel centres covers them
        // on the other side than in the window, and every frame must be drawn the same way.
        let use_store = partial_state.is_some()
            && rotation_angle_degrees == 0.
            && translation == (0., 0.)
            && !self.rendering_notifier_may_draw.get()
            && partial::frame_store_enabled_from_env();
        let canvas_for_store = self.canvas.borrow().as_ref().cloned();
        let store_target = match (use_store, &canvas_for_store) {
            (true, Some(canvas)) => self.frame_store.borrow_mut().target_for(
                surface_size.width,
                surface_size.height,
                |w, h| store_texture(canvas, w, h),
            ),
            _ => {
                // A snapshot leaves the store alone.
                if render_target == femtovg::RenderTarget::Screen {
                    self.frame_store.borrow_mut().invalidate();
                }
                None
            }
        };
        // The store holds the previous frame unless it was just made.
        let store_holds_previous = store_target.as_ref().is_some_and(|(_, valid)| *valid);
        let can_repaint_part = can_repaint_part && (store_target.is_none() || store_holds_previous);
        // What the back buffer misses besides this frame's change, copied from the store; `None`
        // copies all of it.
        let copy_missed = store_target
            .as_ref()
            .filter(|_| can_repaint_part)
            .and_then(|_| self.damage_history.borrow().region_for_age(buffer_age));
        let draw_target =
            store_target.as_ref().map_or(render_target, |(texture, _)| texture.as_render_target());
        let mut copy_region: Option<DirtyRegion> = None;

        window_inner
            .draw_contents(|components, post_render| -> Result<(), PlatformError> {
                // self.canvas is checked for being Some(...) at the beginning of this function
                let canvas = self.canvas.borrow().as_ref().unwrap().clone();

                let window_background_brush =
                    window_inner.window_item().map(|w| w.as_pin_ref().background());

                {
                    let mut femtovg_canvas = canvas.borrow_mut();
                    // We pass an integer that is greater than or equal to the scale factor as
                    // dpi / device pixel ratio as the anti-alias of femtovg needs that to draw text clearly.
                    // We need to care about that `ceil()` when calculating metrics.
                    femtovg_canvas.set_size(surface_size.width, surface_size.height, scale);
                    select_render_target(&mut femtovg_canvas, draw_target);
                    femtovg_canvas.reset();
                    femtovg_canvas.rotate(rotation_angle_degrees.to_radians());
                    femtovg_canvas.translate(translation.0, translation.1);
                }

                // A gradient that isn't opaque blends over what the target holds, which may
                // be undefined.
                let clear_color =
                    if let Some(Brush::SolidColor(clear_color)) = &window_background_brush {
                        Some(self::itemrenderer::to_femtovg_color(clear_color))
                    } else if window_background_brush.as_ref().is_some_and(|b| !b.is_opaque()) {
                        Some(femtovg::Color::rgba(0, 0, 0, 0))
                    } else {
                        None
                    };

                self.graphics_cache.clear_cache_if_scale_factor_changed(window);
                self.layer_cache.clear_cache_if_scale_factor_changed(window);
                self.box_shadow_cache.clear_cache_if_scale_factor_changed(window);

                let item_renderer = self::itemrenderer::GLItemRenderer::new(
                    &canvas,
                    &self.graphics_cache,
                    &self.layer_cache,
                    &self.texture_cache,
                    &self.box_shadow_cache,
                    &self.text_layout_cache,
                    window,
                    window_size.width,
                    window_size.height,
                    draw_target,
                );

                let render_scene = |item_renderer: &mut dyn ItemRenderer| {
                    if let Some(window_item_rc) = window_inner.window_item_rc() {
                        let window_item =
                            window_item_rc.downcast::<i_slint_core::items::WindowItem>().unwrap();
                        if let Brush::SolidColor(..) = window_item.as_pin_ref().background() {
                            // The background was cleared to it.
                        } else {
                            // Draws the window background as gradient
                            item_renderer.draw_rectangle(
                                window_item.as_pin_ref(),
                                &window_item_rc,
                                i_slint_core::lengths::logical_size_from_api(
                                    window.size().to_logical(window_inner.scale_factor()),
                                ),
                                &window_item.as_pin_ref().cached_rendering_data,
                            );
                        }
                    }

                    for (component, origin) in components {
                        if let Some(component) = ItemTreeWeak::upgrade(component) {
                            i_slint_core::item_rendering::render_component_items(
                                &component,
                                item_renderer,
                                *origin,
                                &window_adapter,
                            );
                        }
                    }

                    post_render(item_renderer);
                };

                let clear = |area: Option<partial::DeviceRect>| {
                    let Some(clear_color) = clear_color else { return };
                    let area = area.unwrap_or(partial::DeviceRect {
                        x: 0,
                        y: 0,
                        width: surface_size.width,
                        height: surface_size.height,
                    });
                    canvas.borrow_mut().clear_rect(
                        area.x,
                        area.y,
                        area.width,
                        area.height,
                        clear_color,
                    );
                    if store_target.is_some() {
                        // Tetogram: a clear of part of a texture now and then leaves a block of
                        // 2×2 pixels as it was (Mesa radeonsi); a fill doesn't. The clear above
                        // still resets the stencil.
                        partial::fill_exactly(&mut canvas.borrow_mut(), area, clear_color);
                    }
                };

                let notify_before_rendering = || -> Result<(), PlatformError> {
                    let mut notifier = self.rendering_notifier.borrow_mut();
                    let Some(notifier_fn) = notifier.as_mut() else { return Ok(()) };
                    if self.rendering_notifier_may_draw.get() {
                        let mut femtovg_canvas = canvas.borrow_mut();
                        // For the BeforeRendering rendering notifier callback it's important that this happens *after* clearing
                        // the back buffer, in order to allow the callback to provide its own rendering of the background.
                        // femtovg's clear_rect() will merely schedule a clear call, so flush right away to make it immediate.
                        let commands = femtovg_canvas.flush_to_output(surface.render_output());
                        self.graphics_backend.submit_commands(commands);

                        femtovg_canvas.set_size(surface_size.width, surface_size.height, scale);
                        select_render_target(&mut femtovg_canvas, draw_target);
                    }
                    self.with_graphics_api(|api| {
                        notifier_fn.notify(RenderingState::BeforeRendering, &api)
                    })
                };

                let metrics;
                let mut passes: Vec<partial::DeviceRect> = Vec::new();

                if let Some(partial_state) =
                    partial_state.filter(|_| can_repaint_part || track_resize)
                {
                    let known_items = partial_state.cached_items();
                    let mut partial_renderer = partial_state.create_partial_renderer(item_renderer);

                    // What the target misses besides this frame's change: the store nothing.
                    // After a frame drawn without the partial renderer, its cache doesn't know
                    // what's in the target (nor where a scroll left the content): all of it.
                    let cache_knows_target = !self.untracked_frame.take();
                    let missed = if !cache_knows_target {
                        None
                    } else if store_target.is_some() {
                        can_repaint_part.then(DirtyRegion::default)
                    } else {
                        can_repaint_part
                            .then(|| self.damage_history.borrow().region_for_age(buffer_age))
                            .flatten()
                    };
                    if store_target.is_some() && missed.is_some() {
                        partial_renderer.enable_scroll_shift(scale_factor);
                    }

                    let logical_window_size = i_slint_core::lengths::logical_size_from_api(
                        window_size.to_logical(window_inner.scale_factor()),
                    );
                    let whole_window = LogicalRect::from_size(logical_window_size);
                    let this_frame = partial_state.apply_dirty_region(
                        &mut partial_renderer,
                        components,
                        logical_window_size,
                        Some(missed.clone().unwrap_or_else(|| whole_window.into())),
                    );

                    // How much of the tree this frame visited tells whether drawing a resize
                    // through the partial renderer pays.
                    self.resize_tracking.set(self.resize_tracking.get().after_partial_frame(
                        track_resize,
                        partial_renderer.visited_items(),
                        known_items,
                    ));

                    let mut history = self.damage_history.borrow_mut();
                    if store_target.is_some() {
                        copy_region = match (&missed, &copy_missed) {
                            (Some(_), Some(copy_missed)) => Some(this_frame.union(copy_missed)),
                            _ => None,
                        };
                    }
                    if missed.is_some() {
                        let repaint = partial::device_rects(
                            &partial_renderer.dirty_region,
                            scale_factor,
                            surface_size.width,
                            surface_size.height,
                        );
                        passes = partial::plan_passes(&repaint);
                        let changed = if self.partial_debug == partial::DebugMode::Outline {
                            passes.clone()
                        } else {
                            partial::device_rects(
                                &this_frame,
                                scale_factor,
                                surface_size.width,
                                surface_size.height,
                            )
                        };
                        damage = Some(
                            changed
                                .iter()
                                .map(|r| DamageRect {
                                    x: r.x as i32,
                                    y: r.y as i32,
                                    width: r.width as i32,
                                    height: r.height as i32,
                                })
                                .collect(),
                        );
                        history.push(Some(this_frame));

                        if self.partial_debug == partial::DebugMode::Log {
                            let repainted: u64 = passes.iter().map(|r| r.area()).sum();
                            i_slint_core::debug_log!(
                                "FemtoVG: buffer age {buffer_age}, repainting {:.2}% in {} pass(es), {} items visited",
                                repainted as f64 * 100.
                                    / (surface_size.width as f64 * surface_size.height as f64),
                                passes.len(),
                                partial_renderer.visited_items()
                            );
                        }
                    } else {
                        // A buffer of unknown age is repainted as a whole, but the frame
                        // differs from the previous one only by what changed. A resized one
                        // differs as a whole, and so does one after a frame drawn without the
                        // partial renderer (what changed is known since the frame before that).
                        history.push((can_repaint_part && cache_knows_target).then_some(this_frame));
                        if self.partial_debug == partial::DebugMode::Log {
                            i_slint_core::debug_log!(
                                "FemtoVG: buffer age {buffer_age}, repainting all"
                            );
                        }
                    }
                    drop(history);
                    history_pushed = true;

                    if missed.is_some() {
                        // Only a notifier that doesn't draw gets here, so it doesn't need to
                        // come after the clearing.
                        notify_before_rendering()?;
                        if let (Some(shift), Some((texture, _))) =
                            (partial_renderer.scroll_shift(), &store_target)
                            && !{
                                // The scratch texture is made with the first scroll, and kept.
                                let mut store = self.frame_store.borrow_mut();
                                store.prepare_scratch(|w, h| store_texture(&canvas, w, h));
                                store.move_pixels(
                                    &mut canvas.borrow_mut(),
                                    texture,
                                    partial::device_shift(shift, scale_factor),
                                )
                            }
                        {
                            // Unexpected: draw all of it.
                            passes = vec![partial::DeviceRect {
                                x: 0,
                                y: 0,
                                width: surface_size.width,
                                height: surface_size.height,
                            }];
                        }
                        for pass in &passes {
                            // Each pass makes everything in its rectangle anew, and nothing
                            // else, so where passes overlap the later one just repeats it.
                            clear(Some(*pass));
                            let area = pass.to_logical(scale_factor);
                            partial_renderer.dirty_region = area.into();
                            partial_renderer.save_state();
                            partial_renderer.combine_clip(area, Default::default());
                            render_scene(&mut partial_renderer);
                            partial_renderer.restore_state();
                        }
                    } else {
                        clear(None);
                        notify_before_rendering()?;
                        render_scene(&mut partial_renderer);
                    }

                    metrics = partial_renderer.actual_renderer.metrics();
                    if let Some(collector) = &self.rendering_metrics_collector.borrow().as_ref() {
                        collector.measure_frame_rendered(&mut partial_renderer, metrics);
                        if collector.draws_overlay()
                            || collector.refresh_mode()
                                == i_slint_core::graphics::rendering_metrics_collector::RefreshMode::FullSpeed
                        {
                            partial_state.force_screen_refresh();
                        }
                    }
                } else {
                    if partial_state.is_some() {
                        // The whole frame is drawn, as without partial repaints (and as fast):
                        // the dirty region isn't computed. The cache keeps what it knew: its
                        // trackers keep tracking, and the first frame after the resize compares
                        // the items with it (and is drawn whole as well, since the history
                        // doesn't know this one).
                        self.damage_history.borrow_mut().push(None);
                        history_pushed = true;
                        self.untracked_frame.set(true);
                        if resized {
                            self.resize_tracking
                                .set(self.resize_tracking.get().after_untracked_resize());
                        }
                    }
                    let mut item_renderer = item_renderer;
                    clear(None);
                    notify_before_rendering()?;
                    render_scene(&mut item_renderer);

                    metrics = item_renderer.metrics();
                    if let Some(collector) = &self.rendering_metrics_collector.borrow().as_ref() {
                        collector.measure_frame_rendered(&mut item_renderer, metrics);
                    }
                }

                if let Some((texture, _)) = &store_target {
                    // The frame goes from the store to the window: what changed and what the
                    // back buffer misses, or all of it.
                    let rects = match &copy_region {
                        Some(region) => partial::device_rects(
                            region,
                            scale_factor,
                            surface_size.width,
                            surface_size.height,
                        ),
                        None => vec![partial::DeviceRect {
                            x: 0,
                            y: 0,
                            width: surface_size.width,
                            height: surface_size.height,
                        }],
                    };
                    let mut canvas = canvas.borrow_mut();
                    canvas.set_render_target(render_target);
                    partial::copy_image(&mut canvas, texture.id, &rects, (0, 0));
                    self.frame_store.borrow_mut().frame_drawn();
                }

                if self.partial_debug == partial::DebugMode::Outline && !passes.is_empty() {
                    self.outline_passes(&mut canvas.borrow_mut(), &passes);
                }

                let commands = canvas.borrow_mut().flush_to_output(surface.render_output());
                self.graphics_backend.submit_commands(commands);

                // Delete any images and layer images (and their FBOs) before making the context not current anymore, to
                // avoid GPU memory leaks.
                self.texture_cache.borrow_mut().drain();
                Ok(())
            })
            .unwrap_or(Ok(()))?;

        if partial_state.is_some() && !history_pushed {
            // Nothing was drawn, but the frame is presented all the same.
            self.damage_history.borrow_mut().push(None);
            self.last_frame_geometry.set(None);
        }

        if let Some(callback) = self.rendering_notifier.borrow_mut().as_mut() {
            self.with_graphics_api(|api| callback.notify(RenderingState::AfterRendering, &api))?;
        }

        match damage {
            Some(mut damage) => {
                if damage.is_empty() {
                    // Nothing changed. No rectangles would mean all of the frame changed.
                    damage.push(DamageRect { x: 0, y: 0, width: 1, height: 1 });
                }
                self.graphics_backend.present_surface_with_damage(surface, &damage)?;
            }
            None => self.graphics_backend.present_surface(surface)?,
        }
        self.frame_count.set(self.frame_count.get().wrapping_add(1));
        Ok(DrawOutcome::Success)
    }

    /// Outlines the repainted rectangles, in a colour that changes with every frame.
    fn outline_passes(
        &self,
        canvas: &mut femtovg::Canvas<B::Renderer>,
        passes: &[partial::DeviceRect],
    ) {
        const COLORS: [(u8, u8, u8); 6] =
            [(255, 0, 0), (0, 200, 0), (0, 0, 255), (255, 160, 0), (200, 0, 200), (0, 180, 180)];
        let (r, g, b) = COLORS[self.frame_count.get() as usize % COLORS.len()];
        canvas.save();
        canvas.reset();
        let mut path = femtovg::Path::new();
        for pass in passes {
            path.rect(
                pass.x as f32 + 1.,
                pass.y as f32 + 1.,
                (pass.width as f32 - 2.).max(0.),
                (pass.height as f32 - 2.).max(0.),
            );
        }
        canvas.stroke_path(
            &path,
            &femtovg::Paint::color(femtovg::Color::rgba(r, g, b, 200)).with_line_width(2.),
        );
        canvas.restore();
    }

    fn with_graphics_api(
        &self,
        callback: impl FnOnce(i_slint_core::api::GraphicsAPI<'_>),
    ) -> Result<(), PlatformError> {
        self.graphics_backend.with_graphics_api(|api| callback(api.unwrap()))
    }

    fn window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        self.maybe_window_adapter.borrow().as_ref().and_then(|w| w.upgrade()).ok_or_else(|| {
            "Renderer must be associated with component before use".to_string().into()
        })
    }

    #[cfg(any(feature = "wgpu-30", feature = "opengl"))]
    pub(crate) fn reset_canvas(&self, canvas: CanvasRc<B::Renderer>) {
        *self.canvas.borrow_mut() = canvas.into();
        self.rendering_first_time.set(true);
        // A new context comes with a new surface, whose buffers hold nothing yet.
        self.damage_history.borrow_mut().reset();
        *self.frame_store.borrow_mut() = Default::default();
    }
}

#[doc(hidden)]
impl<B: GraphicsBackend> RendererSealed for FemtoVGRenderer<B> {
    fn text_layout_cache(&self) -> Option<&sharedparley::TextLayoutCache> {
        Some(&self.text_layout_cache)
    }

    fn set_rendering_notifier(
        &self,
        callback: Box<dyn i_slint_core::api::RenderingNotifier>,
    ) -> Result<(), i_slint_core::api::SetRenderingNotifierError> {
        let mut notifier = self.rendering_notifier.borrow_mut();
        if notifier.is_some() {
            return Err(SetRenderingNotifierError::AlreadySet);
        }
        self.rendering_notifier_may_draw.set(callback.may_draw());
        *notifier = Some(callback);
        Ok(())
    }

    fn free_graphics_resources(
        &self,
        component: i_slint_core::item_tree::ItemTreeRef,
        items: &mut dyn Iterator<Item = Pin<i_slint_core::items::ItemRef<'_>>>,
    ) -> Result<(), i_slint_core::platform::PlatformError> {
        self.text_layout_cache.component_destroyed(component);
        if let Some(partial_rendering_state) = &self.partial_rendering_state {
            partial_rendering_state.free_graphics_resources(component, items);
        }
        if !self.graphics_cache.is_empty() || !self.layer_cache.is_empty() {
            self.graphics_backend.with_graphics_api(|_| {
                self.graphics_cache.component_destroyed(component);
                self.layer_cache.component_destroyed(component);
            })?;
        }
        Ok(())
    }

    fn set_window_adapter(&self, window_adapter: &Rc<dyn WindowAdapter>) {
        *self.maybe_window_adapter.borrow_mut() = Some(Rc::downgrade(window_adapter));
        self.text_layout_cache.clear_all();
        if let Some(partial_rendering_state) = &self.partial_rendering_state {
            partial_rendering_state.clear_cache();
        }
        self.damage_history.borrow_mut().reset();
        self.last_frame_geometry.set(None);
        self.graphics_backend
            .with_graphics_api(|_| {
                self.frame_store.borrow_mut().invalidate();
                self.graphics_cache.clear_all();
                self.layer_cache.clear_all();
                self.texture_cache.borrow_mut().clear();
                self.box_shadow_cache.clear();
            })
            .ok();
    }

    fn window_adapter(&self) -> Option<Rc<dyn WindowAdapter>> {
        self.maybe_window_adapter
            .borrow()
            .as_ref()
            .and_then(|window_adapter| window_adapter.upgrade())
    }

    fn resize(&self, size: i_slint_core::api::PhysicalSize) -> Result<(), PlatformError> {
        if let Some((width, height)) = size.width.try_into().ok().zip(size.height.try_into().ok()) {
            self.graphics_backend.resize(width, height)?;
        };
        Ok(())
    }

    fn take_snapshot(&self) -> Result<SharedPixelBuffer<Rgba8Pixel>, PlatformError> {
        let size = self
            .maybe_window_adapter
            .borrow()
            .as_ref()
            .and_then(|w| w.upgrade())
            .map(|a| a.size())
            .unwrap_or_default();
        if size.width == 0 || size.height == 0 {
            return Err("take_snapshot: window size is zero".into());
        }
        let canvas = self.canvas.borrow().as_ref().cloned();
        self.graphics_backend
            .take_snapshot_pixels(canvas, size.width, size.height, &|| self.render())
            .unwrap_or_else(|| Err("take_snapshot is not supported by this FemtoVG backend".into()))
    }

    fn supports_transformations(&self) -> bool {
        true
    }

    fn mark_dirty_region(&self, region: DirtyRegion) {
        if let Some(partial_rendering_state) = &self.partial_rendering_state {
            partial_rendering_state.mark_dirty_region(region);
        }
    }
}

impl<B: GraphicsBackend> Drop for FemtoVGRenderer<B> {
    fn drop(&mut self) {
        self.clear_graphics_context().ok();
    }
}

/// The purpose of this trait is to add internal API that's accessed from the winit/linuxkms backends, but not
/// public (as the trait isn't re-exported).
#[doc(hidden)]
pub trait FemtoVGRendererExt {
    fn new_suspended() -> Self;
    fn clear_graphics_context(&self) -> Result<(), i_slint_core::platform::PlatformError>;
    fn render_transformed(
        &self,
        rotation_angle_degrees: f32,
        translation: (f32, f32),
        surface_size: i_slint_core::api::PhysicalSize,
    ) -> Result<DrawOutcome, i_slint_core::platform::PlatformError>;
}

/// The purpose of this trait is to add internal API specific to the OpenGL renderer that's accessed from the winit
/// backend. In this case, the ability to resume a suspended OpenGL renderer by providing a new context.
#[doc(hidden)]
#[cfg(feature = "opengl")]
pub trait FemtoVGOpenGLRendererExt {
    fn set_opengl_context(
        &self,
        #[cfg(any(not(target_arch = "wasm32"), target_os = "emscripten"))]
        opengl_context: impl opengl::OpenGLInterface + 'static,
        #[cfg(all(target_arch = "wasm32", not(target_os = "emscripten")))]
        html_canvas: web_sys::HtmlCanvasElement,
    ) -> Result<(), i_slint_core::platform::PlatformError>;
}

#[doc(hidden)]
impl<B: GraphicsBackend> FemtoVGRendererExt for FemtoVGRenderer<B> {
    /// Creates a new renderer in suspended state without OpenGL. Any attempts at rendering, etc. will produce an error,
    /// until [`Self::set_opengl_context()`] was called successfully.
    fn new_suspended() -> Self {
        Self::new_with_backend(B::new_suspended())
    }

    fn clear_graphics_context(&self) -> Result<(), i_slint_core::platform::PlatformError> {
        // Ensure the context is current before the renderer is destroyed
        self.graphics_backend.with_graphics_api(|api| {
            // If we've rendered a frame before, then we need to invoke the RenderingTearDown notifier.
            if !self.rendering_first_time.get()
                && api.is_some()
                && let Some(callback) = self.rendering_notifier.borrow_mut().as_mut()
            {
                self.with_graphics_api(|api| {
                    callback.notify(RenderingState::RenderingTeardown, &api)
                })
                .ok();
            }

            self.graphics_cache.clear_all();
            self.layer_cache.clear_all();
            self.texture_cache.borrow_mut().clear();
            self.box_shadow_cache.clear();
            // The store's textures go with the context.
            *self.frame_store.borrow_mut() = Default::default();
        })?;

        self.text_layout_cache.clear_all();

        if let Some(canvas) = self.canvas.borrow_mut().take()
            && Rc::strong_count(&canvas) != 1
        {
            i_slint_core::debug_log!(
                "internal warning: there are canvas references left when destroying the window. OpenGL resources will be leaked."
            )
        }

        self.graphics_backend.clear_graphics_context();

        Ok(())
    }

    fn render_transformed(
        &self,
        rotation_angle_degrees: f32,
        translation: (f32, f32),
        surface_size: i_slint_core::api::PhysicalSize,
    ) -> Result<DrawOutcome, i_slint_core::platform::PlatformError> {
        self.internal_render_transformed(rotation_angle_degrees, translation, surface_size)
    }
}

#[cfg(feature = "opengl")]
impl FemtoVGOpenGLRendererExt for FemtoVGRenderer<opengl::OpenGLBackend> {
    fn set_opengl_context(
        &self,
        #[cfg(any(not(target_arch = "wasm32"), target_os = "emscripten"))]
        opengl_context: impl opengl::OpenGLInterface + 'static,
        #[cfg(all(target_arch = "wasm32", not(target_os = "emscripten")))]
        html_canvas: web_sys::HtmlCanvasElement,
    ) -> Result<(), i_slint_core::platform::PlatformError> {
        self.graphics_backend.set_opengl_context(
            self,
            #[cfg(any(not(target_arch = "wasm32"), target_os = "emscripten"))]
            opengl_context,
            #[cfg(all(target_arch = "wasm32", not(target_os = "emscripten")))]
            html_canvas,
        )
    }
}

#[cfg(feature = "opengl")]
pub type FemtoVGOpenGLRenderer = FemtoVGRenderer<opengl::OpenGLBackend>;
