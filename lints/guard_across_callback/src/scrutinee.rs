use std::ops::ControlFlow;

use rustc_data_structures::fx::FxHashSet;
use rustc_hir::{
    BinOpKind, Expr, ExprKind, MatchSource, Node, Pat, PatKind, UnOp,
    intravisit::{self, Visitor},
};
use rustc_lint::LateContext;
use rustc_middle::middle::region::{Scope, ScopeData};
use rustc_span::def_id::DefId;

use super::{CallbackCalls, Guard, Walker, is_guard, report};

pub(super) fn check<'tcx>(
    cx: &LateContext<'tcx>,
    expr: &'tcx Expr<'tcx>,
    reentrant: &FxHashSet<DefId>,
) {
    match expr.kind {
        ExprKind::Match(value, arms, MatchSource::Normal | MatchSource::Postfix) => {
            let Some(first) = arms.first() else { return };
            if let Some(guard) = temporary(cx, value, first.body) {
                for arm in arms {
                    check_branch(cx, guard, arm.pat, arm.guard, arm.body, reentrant);
                }
            }
        }
        // rustc lowers a while let to a loop with an if let inside.
        ExprKind::If(condition, then, otherwise) => {
            if let Some((guard, pat)) = condition_guard(cx, condition, then, reentrant) {
                check_branch(cx, guard, pat, None, then, reentrant);
                if let Some(otherwise) = otherwise
                    && lives_into(cx, guard, otherwise)
                {
                    check_branch(cx, guard, pat, None, otherwise, reentrant);
                }
            }
        }
        _ => {}
    }
}

fn condition_guard<'tcx>(
    cx: &LateContext<'tcx>,
    condition: &'tcx Expr<'tcx>,
    then: &'tcx Expr<'tcx>,
    reentrant: &FxHashSet<DefId>,
) -> Option<(&'tcx Expr<'tcx>, &'tcx Pat<'tcx>)> {
    match condition.kind {
        ExprKind::Let(binding) => Some((temporary(cx, binding.init, then)?, binding.pat)),
        ExprKind::Binary(op, left, right) if op.node == BinOpKind::And => {
            if let Some((guard, pat)) = condition_guard(cx, left, then, reentrant) {
                check_branch(cx, guard, pat, None, right, reentrant);
                Some((guard, pat))
            } else {
                condition_guard(cx, right, then, reentrant)
            }
        }
        _ => None,
    }
}

fn check_branch<'tcx>(
    cx: &LateContext<'tcx>,
    guard: &'tcx Expr<'tcx>,
    pat: &'tcx Pat<'tcx>,
    predicate: Option<&'tcx Expr<'tcx>>,
    body: &'tcx Expr<'tcx>,
    reentrant: &FxHashSet<DefId>,
) {
    let mut lent = Vec::new();
    pat.each_binding(|_, id, _, _| {
        if cx.typeck_results().node_type(id).is_ref() {
            lent.push(id);
        }
    });
    let mut walker = Walker::new(cx.tcx, cx.typing_env());
    // A pattern can move the guard into a local that the arm drops explicitly.
    let id = match pat.kind {
        PatKind::Binding(_, id, _, _) if is_guard(cx, cx.typeck_results().node_type(id)) => id,
        _ => guard.hir_id,
    };
    let mut guards = vec![(id, guard.span)];
    let mut calls = CallbackCalls::new(cx, &mut guards, &lent, &mut walker, reentrant);
    if let Some(predicate) = predicate {
        calls.visit_expr(predicate);
    }
    calls.visit_expr(body);
    report(cx, calls.found, Guard::Temporary(guard.span));
}

fn lives_into(cx: &LateContext<'_>, guard: &Expr<'_>, body: &Expr<'_>) -> bool {
    let tree = cx
        .tcx
        .region_scope_tree(cx.tcx.hir_enclosing_body_owner(guard.hir_id));
    let branch = Scope {
        local_id: body.hir_id.local_id,
        data: ScopeData::Node,
    };
    tree.temporary_scope(guard.hir_id.local_id)
        .temp_lifetime
        .is_some_and(|scope| tree.is_subscope_of(branch, scope))
}

fn borrowed(cx: &LateContext<'_>, expr: &Expr<'_>) -> bool {
    if !cx.typeck_results().expr_adjustments(expr).is_empty() {
        return true;
    }
    let Node::Expr(parent) = cx.tcx.parent_hir_node(expr.hir_id) else {
        return false;
    };
    matches!(
        parent.kind,
        ExprKind::AddrOf(..) | ExprKind::Unary(UnOp::Deref, _)
    )
}

fn temporary<'tcx>(
    cx: &LateContext<'tcx>,
    value: &'tcx Expr<'tcx>,
    body: &'tcx Expr<'tcx>,
) -> Option<&'tcx Expr<'tcx>> {
    struct Find<'a, 'tcx> {
        cx: &'a LateContext<'tcx>,
        value: &'tcx Expr<'tcx>,
        body: &'tcx Expr<'tcx>,
    }
    impl<'tcx> Visitor<'tcx> for Find<'_, 'tcx> {
        type Result = ControlFlow<&'tcx Expr<'tcx>>;

        fn visit_expr(&mut self, expr: &'tcx Expr<'tcx>) -> Self::Result {
            let typeck = self.cx.typeck_results();
            // Passing a guard by value (including to drop) consumes it.
            if matches!(
                expr.kind,
                ExprKind::Call(..)
                    | ExprKind::MethodCall(..)
                    | ExprKind::Match(_, _, MatchSource::TryDesugar(_))
            ) && is_guard(self.cx, typeck.expr_ty(expr))
                && (expr.hir_id == self.value.hir_id || borrowed(self.cx, expr))
                && lives_into(self.cx, expr, self.body)
            {
                return ControlFlow::Break(expr);
            }
            intravisit::walk_expr(self, expr)
        }
    }
    Find { cx, value, body }.visit_expr(value).break_value()
}
