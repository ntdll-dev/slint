// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tetogram: images inside a `StyledText` (`StyledTextStyle::Image` of `StyledText::from_parts`)
//! are drawn by the renderer, in the place of the characters they replace.

use i_slint_core::graphics::{Image, Rgba8Pixel, SharedPixelBuffer};
use i_slint_core::styled_text::{StyledText, StyledTextImage, StyledTextStyle};
use slint_interpreter::{ComponentHandle, Value};

/// Draws "a😀b" with the emoji as an 18 px red image, and checks that a red square of about that
/// size is drawn after the "a", and nothing red elsewhere.
pub fn assert_inline_image_drawn() {
    let compiler = slint_interpreter::Compiler::default();
    let compiled = crate::testing::poll_once(
        compiler.build_from_source(
            r#"
        export component TestCase inherits Window {
            width: 120px;
            height: 40px;
            background: white;
            in property <styled-text> text;
            StyledText {
                x: 10px;
                y: 8px;
                text: root.text;
                default-color: black;
                default-font-size: 14px;
            }
        }
        "#
            .into(),
            "inline_images.slint".into(),
        ),
    )
    .unwrap();
    assert!(!compiled.has_errors());
    let component = compiled.components().last().unwrap().create().unwrap();

    let mut red = SharedPixelBuffer::<Rgba8Pixel>::new(4, 4);
    red.make_mut_slice().fill(Rgba8Pixel { r: 255, g: 0, b: 0, a: 255 });
    let image = StyledTextImage::new(Image::from_rgba8(red), 18., 18.).with_descent(4.);
    let text = "a😀b";
    let emoji = 1..1 + '😀'.len_utf8();
    let no_links: &[(core::ops::Range<usize>, &str)] = &[];
    let styled = StyledText::from_parts(text, &[(emoji, StyledTextStyle::Image(image))], no_links);
    component.set_property("text", Value::StyledText(styled)).unwrap();
    component.show().unwrap();

    let snapshot = component.window().take_snapshot().unwrap();
    let width = snapshot.width() as usize;
    let (mut count, mut left, mut right, mut top, mut bottom) = (0, usize::MAX, 0, usize::MAX, 0);
    for (index, pixel) in snapshot.as_slice().iter().enumerate() {
        if pixel.r > 200 && pixel.g < 60 && pixel.b < 60 {
            let (x, y) = (index % width, index / width);
            count += 1;
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
        }
    }
    assert!((300..=400).contains(&count), "{count} red pixels");
    // After the "a", which starts at x = 10.
    assert!(left > 12 && right < 50, "{left}..{right}");
    assert!((16..=19).contains(&(right - left)), "{left}..{right}");
    assert!((16..=19).contains(&(bottom - top)), "{top}..{bottom}");
    // Around the line of 14 px text at y = 8.
    assert!(top >= 4 && bottom <= 34, "{top}..{bottom}");

    assert_elided_images_show_the_ellipsis();
}

/// Draws a `no-wrap`, `overflow: elide` line of ten 18 px red images in 70 px: the images that
/// fit are on one line, and the ellipsis after them is drawn in the text's colour.
fn assert_elided_images_show_the_ellipsis() {
    let compiler = slint_interpreter::Compiler::default();
    let compiled = crate::testing::poll_once(
        compiler.build_from_source(
            r#"
        export component TestCase inherits Window {
            width: 120px;
            height: 40px;
            background: white;
            in property <styled-text> text;
            StyledText {
                x: 10px;
                y: 8px;
                width: 70px;
                wrap: no-wrap;
                overflow: elide;
                text: root.text;
                default-color: black;
                default-font-size: 14px;
            }
        }
        "#
            .into(),
            "elided_inline_images.slint".into(),
        ),
    )
    .unwrap();
    assert!(!compiled.has_errors());
    let component = compiled.components().last().unwrap().create().unwrap();

    let mut red = SharedPixelBuffer::<Rgba8Pixel>::new(4, 4);
    red.make_mut_slice().fill(Rgba8Pixel { r: 255, g: 0, b: 0, a: 255 });
    let image = StyledTextImage::new(Image::from_rgba8(red), 18., 18.).with_descent(4.);
    let text = "😀".repeat(10);
    let styles: Vec<_> = text
        .match_indices('😀')
        .map(|(start, e)| (start..start + e.len(), StyledTextStyle::Image(image.clone())))
        .collect();
    let no_links: &[(core::ops::Range<usize>, &str)] = &[];
    let styled = StyledText::from_parts(&text, &styles, no_links);
    component.set_property("text", Value::StyledText(styled)).unwrap();
    component.show().unwrap();

    let snapshot = component.window().take_snapshot().unwrap();
    let width = snapshot.width() as usize;
    let (mut red_right, mut red_bottom, mut dark) = (0, 0, Vec::new());
    for (index, pixel) in snapshot.as_slice().iter().enumerate() {
        let (x, y) = (index % width, index / width);
        if pixel.r > 200 && pixel.g < 60 && pixel.b < 60 {
            red_right = red_right.max(x);
            red_bottom = red_bottom.max(y);
        } else if pixel.r < 100 && pixel.g < 100 && pixel.b < 100 {
            dark.push(x);
        }
    }
    // One line of images, cut before the 70 px.
    assert!(red_right > 40 && red_right < 80, "red up to x = {red_right}");
    assert!(red_bottom < 34, "red down to y = {red_bottom}");
    // The ellipsis: dark pixels after the last image, within the width.
    assert!(
        dark.iter().filter(|x| **x > red_right && **x <= 81).count() >= 3,
        "no ellipsis after x = {red_right}: {dark:?}"
    );
}

#[cfg(feature = "software")]
#[test]
fn software_draws_inline_images() {
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    struct SoftwarePlatform;
    impl slint::platform::Platform for SoftwarePlatform {
        fn create_window_adapter(
            &self,
        ) -> Result<std::rc::Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
            let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
            window.set_size(slint::PhysicalSize::new(120, 40));
            Ok(window)
        }
    }
    crate::testing::force_reference_os();
    slint::platform::set_platform(Box::new(SoftwarePlatform)).expect("platform already set");
    assert_inline_image_drawn();
}
