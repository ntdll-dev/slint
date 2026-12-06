// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tetogram: numbers converted to strings in the `commands` of a `Path` are written with a `.`
//! whatever the locale (where a `,` separates numbers in SVG), while other conversions keep the
//! locale's decimal separator.

use slint_interpreter::{ComponentHandle, Value};

/// In the "fr" locale, a rectangle path from (10.5, 8.5) to (90.5, 30.5) built from numbers is
/// drawn there, and a number converted to a string elsewhere still has a comma.
pub fn assert_path_commands_ignore_the_locale() {
    let compiler = slint_interpreter::Compiler::default();
    let compiled = crate::testing::poll_once(
        compiler.build_from_source(
            r#"
        export component TestCase inherits Window {
            width: 100px;
            height: 40px;
            background: white;
            in property <float> left: 10.5;
            in property <float> top: 8.5;
            in property <length> right: 90.5px;
            out property <string> localized: left;
            Path {
                width: 100px;
                height: 40px;
                viewbox-width: 100;
                viewbox-height: 40;
                fill: red;
                commands: "M " + left + " " + top + " L " + right / 1px + " " + top
                    + " L " + right / 1px + " " + (top + 22) + " L " + left + " " + (top + 22) + " Z";
            }
        }
        "#
            .into(),
            "path_commands_locale.slint".into(),
        ),
    )
    .unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics().collect::<Vec<_>>());
    let component = compiled.components().last().unwrap().create().unwrap();
    i_slint_core::window::WindowInner::from_pub(component.window()).context().set_locale("fr");
    assert_eq!(component.get_property("localized").unwrap(), Value::String("10,5".into()));
    component.show().unwrap();

    let snapshot = component.window().take_snapshot().unwrap();
    let width = snapshot.width() as usize;
    let (mut left, mut right, mut top, mut bottom) = (usize::MAX, 0, usize::MAX, 0);
    for (index, pixel) in snapshot.as_slice().iter().enumerate() {
        if pixel.r > 200 && pixel.g < 100 && pixel.b < 100 {
            let (x, y) = (index % width, index / width);
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
        }
    }
    assert!((10..=11).contains(&left) && (89..=90).contains(&right), "x: {left}..{right}");
    assert!((8..=9).contains(&top) && (29..=30).contains(&bottom), "y: {top}..{bottom}");
}

#[cfg(feature = "software")]
#[test]
fn software_path_commands_ignore_the_locale() {
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    struct SoftwarePlatform;
    impl slint::platform::Platform for SoftwarePlatform {
        fn create_window_adapter(
            &self,
        ) -> Result<std::rc::Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
            let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
            window.set_size(slint::PhysicalSize::new(100, 40));
            Ok(window)
        }
    }
    crate::testing::force_reference_os();
    slint::platform::set_platform(Box::new(SoftwarePlatform)).expect("platform already set");
    assert_path_commands_ignore_the_locale();
}
