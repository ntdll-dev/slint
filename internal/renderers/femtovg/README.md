
# Slint FemtoVG Renderer

This crate renders Slint GUIs on the GPU with FemtoVG, through OpenGL,
or through WGPU with Metal, Vulkan, and Direct3D.
Built for WebAssembly, it renders in the browser through WebGL.
It's portable and easier to compile than the Skia renderer,
so the `slint` crate enables it by default with the `renderer-femtovg` feature.

**NOTE**: This library is an **internal** crate of the [Slint project](https://slint.dev).
This crate should **not be used directly** by applications using Slint.
You should use the `slint` crate instead.

**WARNING**: This crate does not follow the semver convention for versioning and can
only be used with `version = "=x.y.z"` in Cargo.toml.

## Partial repainting (OpenGL)

With OpenGL, the renderer repaints only what changed since the frame that the back buffer
holds, when the surface reports the buffer's age (EGL_EXT_buffer_age, GLX_EXT_buffer_age),
and tells the compositor what changed (EGL_KHR/EXT_swap_buffers_with_damage). A buffer of
unknown age, a resize, a scale factor change or a rendering notifier that may draw (one set
with `set_rendering_notifier` rather than `set_non_drawing_rendering_notifier`) repaints all.
Frames with such a notifier are drawn as without partial repainting, without computing what
changed. So are the frames of a resize or a scale factor change when the resize moves most of
the items; when it moves only part of them (only the width changes, and a column of fixed
width stays put), they go through the partial renderer, which skips the subtrees left where
they were. The frames tell which case it is (more or less than half of the items visited).

A resize after cheap partial frames can take longer than without partial repainting even
though it does the same work: with a power-saving CPU governor the core mostly idles between
cheap frames and runs at a lower clock (see the `steps` mode and `BUSY_MS` of
`api/rs/slint/examples/femtovg_frame_cost.rs`).

- `SLINT_FEMTOVG_PARTIAL=0` turns it off.
- `SLINT_DEBUG_PARTIAL=1` outlines each repainted rectangle, in a colour that changes with
  every frame (outlines of earlier frames stay until their area is repainted);
  `SLINT_DEBUG_PARTIAL=log` logs the buffer age, the share of the window repainted and how many
  items the computation of the dirty region visited (only those on the paths to what changed).
