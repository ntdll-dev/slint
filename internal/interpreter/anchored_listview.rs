// Copyright © Tetogram contributors
// SPDX-License-Identifier: GPL-3.0-only

//! Tetogram: the `AnchoredListView` in the interpreter, see
//! `i_slint_core::model::AnchoredListViewProps` and `i_slint_compiler::passes::anchored_listview`.

use crate::eval::{EvalContext, eval_expression, load_property, store_property, try_walk_to};
use crate::instance::{Instance, RepeaterOrConditional, SubComponentInstance};
use crate::prelude::*;
use i_slint_compiler::builtin_functions::BuiltinFunction;
use i_slint_compiler::llr::{self, Expression, LocalMemberIndex, MemberReference};
use i_slint_core::item_tree::{ItemRc, ItemTreeVTable};
use i_slint_core::items::ScrollBehavior;
use i_slint_core::lengths::LogicalLength;
use i_slint_core::model::{AnchoredListViewConfig, AnchoredListViewProperties, ListViewProperties};

/// [`AnchoredListViewProperties`] over the interpreter's `Value`s.
struct ValueAnchoredListViewProps {
    /// In the order of `passes::anchored_listview::PROPERTIES`.
    properties: Vec<MemberReference>,
    ctx_sub: Pin<Rc<SubComponentInstance>>,
}

impl ValueAnchoredListViewProps {
    fn load(&self, index: usize) -> Value {
        load_property(&EvalContext::new(self.ctx_sub.clone()), &self.properties[index])
    }
    fn number(&self, index: usize) -> f32 {
        f64::try_from(self.load(index)).unwrap_or_default() as f32
    }
    fn bool(&self, index: usize) -> bool {
        self.load(index).try_into().unwrap_or_default()
    }
    fn easing(&self, index: usize) -> i_slint_core::animations::EasingCurve {
        match self.load(index) {
            Value::EasingCurve(curve) => curve,
            _ => Default::default(),
        }
    }
}

impl AnchoredListViewProperties for ValueAnchoredListViewProps {
    fn stick_to_end(&self) -> bool {
        self.bool(0)
    }
    fn set_stick_to_end(&self, value: bool) {
        let ctx = EvalContext::new(self.ctx_sub.clone());
        store_property(&ctx, &self.properties[0], Value::Bool(value));
    }
    fn config(&self) -> AnchoredListViewConfig {
        AnchoredListViewConfig {
            can_stick: self.bool(1),
            stick_threshold: self.number(2),
            align_to_end: self.bool(3),
            padding_top: self.number(4),
            padding_bottom: self.number(5),
            cache_extent: self.number(6),
            estimated_row_height: self.number(7),
            end_growth_duration: self.number(8) as i64,
            end_growth_easing: self.easing(9),
            scroll_duration: self.number(10) as i64,
            scroll_easing: self.easing(11),
            scroll_jump_easing: self.easing(12),
            scroll_jump_distance: self.number(13),
            stick_to_start: self.bool(14),
        }
    }
}

/// The layout pass of an `AnchoredListView`, instead of the ListView one.
pub(crate) fn ensure_updated(
    repeater: &RepeaterOrConditional,
    factory: impl Fn() -> VRc<ItemTreeVTable, Instance> + 'static,
    props: &dyn ListViewProperties,
    sub: &Pin<Rc<SubComponentInstance>>,
    listview: &llr::ListViewInfo,
    listview_width: LogicalLength,
    listview_height: LogicalLength,
) -> bool {
    let RepeaterOrConditional::Repeater(repeater) = repeater else {
        unreachable!("listview on a conditional element")
    };
    let anchored =
        ValueAnchoredListViewProps { properties: listview.anchored.clone(), ctx_sub: sub.clone() };
    repeater.as_ref().ensure_updated_anchored_listview_callback(
        factory,
        props,
        &anchored,
        listview_width,
        listview_height,
    )
}

/// Registers the `AnchoredListView` properties as dependencies of the visit.
pub(crate) fn track_changes(sub: &Pin<Rc<SubComponentInstance>>, listview: &llr::ListViewInfo) {
    if !listview.anchored.is_empty() {
        ValueAnchoredListViewProps { properties: listview.anchored.clone(), ctx_sub: sub.clone() }
            .register_as_dependencies();
    }
}

/// Implements the `AnchoredListViewGeometry` and `AnchoredListViewScroll` builtins.
pub(crate) fn call_builtin(
    ctx: &mut EvalContext,
    function: &BuiltinFunction,
    arguments: &[Expression],
) -> Value {
    let Some((
        Expression::PropertyReference(MemberReference::Relative { parent_level, local_reference }),
        rest,
    )) = arguments.split_first()
    else {
        panic!("internal error: invalid arguments to {function:?} {arguments:?}")
    };
    let LocalMemberIndex::Repeater(repeater_idx) = &local_reference.reference else {
        panic!("internal error: invalid arguments to {function:?} {arguments:?}")
    };
    let Some(instance) = try_walk_to(ctx, *parent_level, local_reference) else {
        return Value::Void;
    };
    let RepeaterOrConditional::Repeater(repeater) = &instance.repeaters[*repeater_idx] else {
        panic!("internal error: {function:?} on a conditional element")
    };
    let mut number = |e: &Expression| f64::try_from(eval_expression(ctx, e)).unwrap_or_default();
    match (function, rest) {
        (BuiltinFunction::AnchoredListViewGeometry, [query, value]) => {
            let (query, value) = (number(query), number(value));
            Value::Number(
                repeater.as_ref().anchored_listview_query(query as i32, value as f32) as f64
            )
        }
        (
            BuiltinFunction::AnchoredListViewScroll,
            [Expression::PropertyReference(flickable), row, align, offset, behavior],
        ) => {
            let (row, align, offset) = (number(row), number(align), number(offset));
            let behavior: ScrollBehavior =
                eval_expression(ctx, behavior).try_into().unwrap_or_default();
            if let Some((flickable_instance, flat_idx)) =
                crate::eval::resolve_item_rc_from_ref(ctx, flickable)
            {
                let flickable_rc = ItemRc::new(VRc::into_dyn(flickable_instance), flat_idx as u32);
                repeater.as_ref().anchored_listview_scroll(
                    &flickable_rc,
                    row as i32,
                    align as i32,
                    LogicalLength::new(offset as _),
                    behavior,
                );
            }
            Value::Void
        }
        _ => panic!("internal error: invalid arguments to {function:?} {arguments:?}"),
    }
}
