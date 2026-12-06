// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tetogram: in generated Rust code, numbers converted to strings in the `commands` of a `Path`
//! are written with a `.` whatever the locale, while other conversions keep the locale's decimal
//! separator. (tests/screenshots/path_commands_locale.rs checks the interpreter.)

use slint::Rgb8Pixel;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{PlatformError, WindowAdapter};
use std::rc::Rc;

thread_local! {
    static WINDOW: Rc<MinimalSoftwareWindow> = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
}

struct TestPlatform;
impl slint::platform::Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(WINDOW.with(|window| window.clone()))
    }
}

slint::slint! {
    #[edition = "1.19"]
    export component TestCase inherits Window {
        background: white;
        in property <float> left: 10.5;
        in property <int> top: 8;
        in property <length> right: 90.5px;
        out property <string> localized: left;
        Path {
            width: 100px;
            height: 40px;
            viewbox-width: 100;
            viewbox-height: 40;
            fill: red;
            commands: "M " + left + " " + top + " L " + right / 1px + " " + top + " L " + right / 1px + " "
                + (top + 22.5) + " L " + left + " " + (top + 22.5) + " Z";
        }
    }
}

#[test]
fn path_commands_ignore_the_locale() {
    slint::platform::set_platform(Box::new(TestPlatform)).ok();
    let ui = TestCase::new().unwrap();
    i_slint_core::window::WindowInner::from_pub(ui.window()).context().set_locale("fr");
    assert_eq!(ui.get_localized(), "10,5");
    let window = WINDOW.with(|window| window.clone());
    window.set_size(slint::PhysicalSize::new(100, 40));
    ui.show().unwrap();

    let mut buffer = vec![Rgb8Pixel { r: 0, g: 0, b: 0 }; 100 * 40];
    assert!(window.draw_if_needed(|renderer| {
        renderer.render(buffer.as_mut_slice(), 100);
    }));
    let (mut left, mut right, mut top, mut bottom) = (usize::MAX, 0, usize::MAX, 0);
    for (index, pixel) in buffer.iter().enumerate() {
        if pixel.r > 200 && pixel.g < 100 && pixel.b < 100 {
            let (x, y) = (index % 100, index / 100);
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
        }
    }
    assert!((10..=11).contains(&left) && (89..=90).contains(&right), "x: {left}..{right}");
    assert!((8..=9).contains(&top) && (29..=30).contains(&bottom), "y: {top}..{bottom}");
}
