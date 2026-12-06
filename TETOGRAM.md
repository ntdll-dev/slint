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
