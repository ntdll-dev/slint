// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tetogram: the compiler side of the `AnchoredListView` widget
//! (`widgets/common/anchored-listview.slint`), a ListView for chat histories.
//!
//! A `for` in an `AnchoredListView` is a ListView `for` (`ListViewInfo`) with
//! [`ListViewInfo::anchored`](crate::object_tree::ListViewInfo::anchored) set to the
//! properties in [`PROPERTIES`], which the generated code passes to the run-time layout
//! (`i_slint_core::model::AnchoredListViewProps`). The widget's `anchored-geometry` and
//! `anchored-scroll` functions get bodies that call into that layout, see [`lower_functions`].

use crate::builtin_functions::BuiltinFunction;
use crate::diagnostics::BuildDiagnostics;
use crate::element_type::{ElementType, PropertyLookupMode};
use crate::expression_tree::{Callable, Expression};
use crate::langtype::Type;
use crate::namedreference::NamedReference;
use crate::object_tree::{Component, ElementRc};
use crate::typeregister;
use smol_str::SmolStr;
use std::rc::Rc;

/// The name of the widget.
pub const WIDGET_NAME: &str = "AnchoredListView";

/// The widget's properties that the layout reads, in the order of the fields of
/// `i_slint_core::model::AnchoredListViewProps`. The layout also writes `stick-to-end`.
pub const PROPERTIES: [(&str, Type); 15] = [
    ("stick-to-end", Type::Bool),
    ("can-stick", Type::Bool),
    ("stick-threshold", Type::LogicalLength),
    ("align-to-end", Type::Bool),
    ("content-padding-top", Type::LogicalLength),
    ("content-padding-bottom", Type::LogicalLength),
    ("cache-extent", Type::LogicalLength),
    ("estimated-row-height", Type::LogicalLength),
    ("end-growth-duration", Type::Duration),
    ("end-growth-easing", Type::Easing),
    ("scroll-duration", Type::Duration),
    ("scroll-easing", Type::Easing),
    ("scroll-jump-easing", Type::Easing),
    ("scroll-jump-distance", Type::LogicalLength),
    ("stick-to-start", Type::Bool),
];

/// Whether an element of type `ty` can hold a ListView `for`.
pub fn is_listview_type(ty: &ElementType) -> bool {
    let name = ty.to_string();
    name == "ListView" || name == WIDGET_NAME
}

/// The references to the properties in [`PROPERTIES`] of `listview`, if it's an `AnchoredListView`.
pub fn anchored_properties(listview: &ElementRc) -> Option<Vec<NamedReference>> {
    {
        let element = listview.borrow();
        if element.base_type.to_string() != WIDGET_NAME
            || !PROPERTIES.iter().all(|(name, ty)| {
                element.lookup_property(name, PropertyLookupMode::InternalName).property_type == *ty
            })
        {
            return None;
        }
    }
    let properties = PROPERTIES
        .iter()
        .map(|(name, _)| NamedReference::new(listview, SmolStr::new_static(name)))
        .collect::<Vec<_>>();
    properties[0].mark_as_set();
    Some(properties)
}

/// Gives the `anchored-geometry` and `anchored-scroll` functions of each `AnchoredListView`
/// bodies that call into the layout of its `for`. Like `listview::lower_ensure_row_visible`.
pub fn lower_functions(root_component: &Rc<Component>, _diag: &mut BuildDiagnostics) {
    crate::object_tree::recurse_elem_including_sub_components(
        root_component,
        &None,
        &mut |element_rc: &ElementRc, parent: &Option<ElementRc>| {
            let element = element_rc.borrow();
            let Some(anchored) = element
                .repeated
                .as_ref()
                .and_then(|r| r.is_listview.as_ref())
                .and_then(|lv| lv.anchored.first())
            else {
                return Some(element_rc.clone());
            };
            let listview = anchored.element();
            let Some(flickable) = parent
                .as_ref()
                .filter(|p| p.borrow().builtin_type().is_some_and(|b| b.name == "Flickable"))
            else {
                return Some(element_rc.clone());
            };
            let repeater = Expression::ElementReference(Rc::downgrade(element_rc));
            let parameter = |index, ty| Expression::FunctionParameterReference { index, ty };
            let scroll_behavior =
                Type::Enumeration(typeregister::BUILTIN.enums.ScrollBehavior.clone());
            let bodies = [
                (
                    "anchored-geometry",
                    BuiltinFunction::AnchoredListViewGeometry,
                    vec![repeater.clone(), parameter(0, Type::Int32), parameter(1, Type::Float32)],
                ),
                (
                    "anchored-scroll",
                    BuiltinFunction::AnchoredListViewScroll,
                    vec![
                        repeater,
                        Expression::ElementReference(Rc::downgrade(flickable)),
                        parameter(0, Type::Int32),
                        parameter(1, Type::Int32),
                        parameter(2, Type::LogicalLength),
                        parameter(3, scroll_behavior),
                    ],
                ),
            ];
            let listview = listview.borrow();
            for (name, function, arguments) in bodies {
                let Some(binding) = listview.bindings.binding_cell_including_synthetic(name) else {
                    // An unused function was removed.
                    continue;
                };
                binding.borrow_mut().expression = Expression::FunctionCall {
                    function: Callable::Builtin(function),
                    arguments,
                    source_location: None,
                };
            }
            Some(element_rc.clone())
        },
    );
}
