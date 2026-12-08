# Slint fork for Tetogram

This is a fork of [Slint](https://github.com/slint-ui/slint) used by
[Tetogram](https://github.com/ntdll-dev/tetogram), an unofficial Telegram client.

- `master` = a Slint release tag plus Tetogram commits on top (one change per commit).
- Changes are made for Tetogram only and are not sent upstream.
- **Licence of the Tetogram changes:** every commit added in this fork on top of the Slint release
  tag is licensed under **GPL-3.0-only**. Slint's own files keep their original licensing
  (GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0); as a whole,
  this fork is used and distributed under GPL-3.0-only.

## Changes on top of v1.19.1

- `core: underline StyledText links only under the mouse`
- `core: StyledText overflow and wrap properties`
- `core: StyledText trailing box (room for the time of a message)`
- `core: StyledText::from_parts and raw_text`
- `core: AnchoredListView layout (row heights, anchor, stick to end, scroll to a row)`
- `compiler: AnchoredListView widget`
- `tests: AnchoredListView scenarios`
- `core: AnchoredListView fixes (a two-way content-y keeps the bounds, rows measured in place, end growth after measuring)`
- `core: images inside StyledText (StyledTextStyle::Image, drawn by femtovg, skia and software)`
- `tests: images inside StyledText drawn by FemtoVG, Skia and the software renderer`
- `core: Window::set_non_drawing_rendering_notifier (renderers keep partial rendering with it)`
- `core: partial renderer repaints all children of a changed Layer`
- `femtovg: repaint only what changed with OpenGL (buffer age, swap with damage)`
- `tests: FemtoVG partial frames equal full frames (EGL pbuffer swap chains of 1-3 buffers)`
- `examples: FemtoVG partial repaint benchmark (24 px spinner over a window of text)`
- `core: StyledText images keep a no-wrap line whole and an elided line cut among them shows its ellipsis`
- `examples: frame cost of a big tree of items (typing dots, scrolling and resizing over ~3000 items)`
- `core: partial renderer visits only the subtrees where something changed (children trackers) and skips drawing those outside the dirty region`
- `femtovg: frames repainted whole for a resize are drawn as without partial repainting`
- `core: the caret and the selection of a TextInput repaint only their region with the partial renderer`
- `compiler: numbers in Path commands are converted to strings with a dot whatever the locale`
- `examples: frame cost of resizes through the windowing system (steps mode, CPU load option)`
- `femtovg: resize frames go through the partial renderer when the resize moves only part of the tree`
- `tests: StyledText screenshot references without link underlines`
- `core: AnchoredListView keeps a scroll requested before its first layout (from an init)`
- `compiler: AnchoredListView first-visible-row is the row below an edge on a row boundary`
- `core: AnchoredListView stick-to-start (a chat list at its start stays there, the row at the top edge moving up keeps the pixel position)`
- `feat(core): StyledText line-height (one height for every line, as Telegram Desktop lays text out)`
- `feat(core): StyledText inline code size, color and background (code-font-size, code-color, code-capsule, code-background)`
- `feat(software): hinted glyph outlines like FemtoVG and FreeType hintslight; text metrics bench`
- `feat(winit): port the winit backend to winit 0.31 with native drag and drop (upstream feature/winit-0.31)`
- `build(winit): winit, winit-wayland and winit-x11 0.31.0-beta.4 (reworked data transfer, X11 drag state reset)`
- `docs: winit 0.31 notes in TETOGRAM.md (AccessKit disabled, native popups on a side branch, what Wayland needs checked)`
- `fix(core): StyledText without a selection lets mouse events away from links through, as Text does`
- `fix(core): AnchoredListView rows above the anchor removed or inserted renumber the visible rows at once (first/last-visible-row and visible-range-changed before the layout moves content-y)`
- `feat(core): Flickable wheel and touchpad scrolling as Telegram Desktop (a wheel step moves at once, Ctrl/Shift with the wheel scroll by pages, a touchpad fling decays as v0·e^(−4t) from the last 150 ms of the gesture)`
- `feat(winit): touchpad scroll deltas ×2.5 on Wayland, as Telegram Desktop's kMagicScrollMultiplier`
- `feat(core): StyledText hovered-url — the link under the mouse (the address link-clicked would get; set by moves and presses of any button, empty elsewhere and once the mouse leaves)`
- `feat(core): StyledText selection-start/-end and selected-text (the selection in characters of the text without markup, and the string copy() would put on the clipboard; 0/0 and empty without a selection)`
- `perf(core): a scroll over one colour moves the pixels drawn already and repaints the uncovered strip, what changed and what's drawn over the list (software renderer with a reused buffer; SLINT_SCROLL_SHIFT=0 turns it off)`
- `perf(femtovg): frames drawn through a frame store (a texture holding the previous frame: the back buffer gets a copy of what it misses), scrolls move its pixels (SLINT_FEMTOVG_FRAME_STORE=0 turns it off)`
- `fix(core): moved pixels repaint rows the content moved past (an AnchoredListView keeping its anchor while rows load above), edge pixels at fractional scales and layer subtrees count as drawn; FemtoVG draws whole after an untracked frame, without the store when the window is larger than a texture`
- `fix(core): the drag image and the cursor a renderer draws stay over a scroll that moves pixels; FemtoVG doesn't take the change of a frame after an untracked one for what its back buffers miss`
- `feat(compiler): split the generated Rust code over several crates (RustPartition: each crate compiles the same .slint and generates its part, the others through glob imports, an LLR fingerprint checked at compile time); slint-build writes the generated file only when it changed`

## winit 0.31

The winit backend runs on winit `=0.31.0-beta.4` (winit-wayland and winit-x11 too), ported from
upstream's `feature/winit-0.31` branch (see the commit message of the port for the upstream
commits). glutin and glutin-winit come from https://github.com/slint-ui/glutin at `310aa11cf0`
(winit 0.31.0-beta.4).

- **AccessKit is disabled**, as on upstream's branch: `accesskit_winit` has no release for
  winit 0.31 yet (0.34.2 needs winit 0.30). The `accessibility` feature only builds the core
  part; `enable_accesskit` in `internal/backends/winit/build.rs` is `false`. Re-enable it with
  an `accesskit_winit` release for winit 0.31.
- **Native popup windows are not on master**: upstream's `54f6e0d1d` (a `PopupWindow` in its own
  native window on Wayland, Windows and macOS) changes how Tetogram's menus are shown on Wayland
  and could not be checked here; it is kept on the branch `winit-031-native-popups`, one commit on top of the port.
- Not checked on Wayland in the fork's CI or tests (no headless compositor): incoming drops from
  a file manager, outgoing drags with an image, IME, fractional scale, frame throttling.
