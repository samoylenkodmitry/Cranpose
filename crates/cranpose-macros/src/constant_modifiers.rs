//! Modifier chains of constants, built once.
//!
//! A chain such as `Modifier::empty().fill_max_width().height(16.0)` gives
//! the same modifier every time it runs when each builder reads only its
//! receiver and arguments and each argument is a constant. Rebuilt on each
//! recomposition, it costs an allocation an element, and the node it goes to
//! compares it element by element with the one it holds and drops it. The
//! macro keeps such a chain in the thread's table of kept modifiers instead,
//! under a key of its source position: the first run builds it, later runs
//! hand out the same chain, which the node finds equal by identity. A chain
//! whose head reads a variable keeps its constant tail the same way and
//! joins it to the head with `then`, which is what each builder does.
//!
//! Only the builders in [`PURE_BUILDERS`] take part. They are inherent
//! methods of `Modifier`, which no trait method can stand in for, and a test
//! in cranpose-ui checks that each one builds the same modifier under other
//! densities and layout directions.

use proc_macro2::{Span, TokenStream as TokenStream2};
use syn::{
    Expr, ExprCall, ExprMethodCall, Lit, UnOp,
    visit_mut::{self, VisitMut},
};

/// The `Modifier` builders that read nothing but their receiver and their
/// arguments.
pub(crate) const PURE_BUILDERS: &[&str] = &[
    "align",
    "background",
    "border",
    "clip_to_bounds",
    "fill_max_height",
    "fill_max_height_fraction",
    "fill_max_size",
    "fill_max_size_fraction",
    "fill_max_width",
    "fill_max_width_fraction",
    "height",
    "height_in",
    "offset",
    "padding",
    "padding_each",
    "padding_horizontal",
    "padding_symmetric",
    "padding_vertical",
    "required_height",
    "required_size",
    "required_width",
    "rounded_corner_shape",
    "rounded_corners",
    "size",
    "size_in",
    "size_points",
    "weight",
    "weight_with_fill",
    "width",
    "width_in",
    "wrap_content_height",
    "wrap_content_size",
    "wrap_content_width",
];

// Pure builders that cannot be evaluated through `__ConstModifier`: boxed
// elements and `weight_with_fill`.
const NON_CONST_PURE_BUILDERS: &[&str] = &[
    "border",
    "weight_with_fill",
    "wrap_content_height",
    "wrap_content_size",
    "wrap_content_width",
];

const MAX_CONST_PACKED_BUILDERS: usize = 4;

// Pure builders whose element is boxed in an `Rc` rather than carried by
// value: keeping a constant prefix that holds one avoids rebuilding that `Rc`
// even when later builders in the chain are dynamic.
const BOXED_PURE_BUILDERS: &[&str] = &[
    "border",
    "wrap_content_height",
    "wrap_content_size",
    "wrap_content_width",
];

/// The functions that make a constant from constants, besides tuple struct
/// and enum variant constructors.
const CONSTANT_CALLS: &[&[&str]] = &[
    &["Color", "rgb"],
    &["Color", "rgba"],
    &["Color", "from_rgb_u8"],
    &["Color", "from_rgba_u8"],
];

/// The fewest constant builders after a builder that reads a variable that
/// are kept as one tail: one builder costs about what joining a kept tail
/// costs.
const MIN_KEPT_TAIL: usize = 2;

/// Keeps each modifier chain of constants in `block`, closures included,
/// and the constant tail of each chain that starts with other builders, in
/// the thread's table of kept modifiers in the crate that `ui_path` names.
/// Nested items keep nothing.
pub(crate) fn keep_constant_modifiers(
    core_path: &TokenStream2,
    ui_path: &TokenStream2,
    block: &mut syn::Block,
) {
    let mut keeper = Keeper {
        core_path,
        ui_path,
        next_index: 0,
    };
    keeper.visit_block_mut(block);
}

struct Keeper<'a> {
    core_path: &'a TokenStream2,
    ui_path: &'a TokenStream2,
    next_index: u32,
}

#[derive(Clone, Copy)]
enum DynamicSuffix {
    // Only `.then(...)` follows the prefix, so the suffix can evaluate to
    // `Modifier::empty()` and return a kept multi-element prefix unchanged.
    MaybeEmpty,
    // At least one non-`.then` builder or non-empty constant tail follows, so
    // a kept multi-element prefix would always be copied on join.
    AlwaysNonEmpty,
}

impl Keeper<'_> {
    // `chain`, a modifier chain of constants, kept under a key of its own,
    // or evaluated as a `const` packed value when every builder is const-packable.
    fn kept(&mut self, chain: Expr) -> Expr {
        let index = self.next_index;
        self.next_index += 1;
        let core_path = self.core_path;
        let ui_path = self.ui_path;
        let key = syn::Ident::new("__CRANPOSE_CONSTANT_KEY", Span::mixed_site());
        let kept_call: Expr = syn::parse_quote! {
            #ui_path::__kept_modifier(
                {
                    const #key: #core_path::Key =
                        #core_path::constant_value_key(file!(), line!(), column!(), #index);
                    #key
                },
                || #chain,
            )
        };
        if let Some(const_chain) = rewrite_const_chain(&chain, ui_path) {
            let value = syn::Ident::new("__CRANPOSE_CONST_MODIFIER", Span::mixed_site());
            return syn::parse_quote! {
                {
                    const #value: ::core::option::Option<#ui_path::Modifier> =
                        #const_chain.into_modifier();
                    match #value {
                        ::core::option::Option::Some(modifier)
                            if !#ui_path::__modifier_inspector_enabled() =>
                        {
                            modifier
                        }
                        _ => #kept_call,
                    }
                }
            };
        }
        kept_call
    }
    // Walks a dynamic `Modifier::empty()...` chain without lifting a constant
    // prefix made solely of plain builders when a non-empty suffix follows
    // (which would copy a shared list immediately, or wrap a zero-allocation
    // single plain element in a table lookup). Arguments of every link are
    // still visited for nested chains and closures.
    fn visit_dynamic_chain(&mut self, expr: &mut Expr, mut suffix: DynamicSuffix) {
        let mut current = expr;
        loop {
            if let Some((builders, true)) = chain_builders(current)
                && builders > 0
            {
                let keep = chain_has_boxed_builder(current)
                    || (matches!(suffix, DynamicSuffix::MaybeEmpty) && builders >= 2);
                if keep {
                    let chain = std::mem::replace(current, Expr::Verbatim(TokenStream2::new()));
                    *current = self.kept(chain);
                }
                return;
            }
            let Expr::MethodCall(call) = current else {
                visit_mut::visit_expr_mut(self, current);
                return;
            };
            if call.method != "then" {
                suffix = DynamicSuffix::AlwaysNonEmpty;
            }
            for arg in &mut call.args {
                self.visit_expr_mut(arg);
            }
            current = &mut call.receiver;
        }
    }
}

impl VisitMut for Keeper<'_> {
    fn visit_expr_mut(&mut self, expr: &mut Expr) {
        match expr {
            // A const block takes no calls, and a macro shows no expressions.
            Expr::Const(_) | Expr::Macro(_) => {}
            _ if is_constant_chain(expr) => {
                let chain = std::mem::replace(expr, Expr::Verbatim(TokenStream2::new()));
                *expr = self.kept(chain);
            }
            _ => match take_constant_tail(expr) {
                Some(mut head) => {
                    let tail = std::mem::replace(expr, Expr::Verbatim(TokenStream2::new()));
                    let tail = self.kept(tail);
                    // The head's arguments read variables, and may hold
                    // chains or closures of their own.
                    self.visit_dynamic_chain(&mut head, DynamicSuffix::AlwaysNonEmpty);
                    *expr = syn::parse_quote! { #head.then(#tail) };
                }
                None if is_modifier_chain(expr) => {
                    self.visit_dynamic_chain(expr, DynamicSuffix::MaybeEmpty);
                }
                None => visit_mut::visit_expr_mut(self, expr),
            },
        }
    }

    fn visit_item_mut(&mut self, _item: &mut syn::Item) {}
}

fn is_modifier_chain(expr: &Expr) -> bool {
    let Expr::MethodCall(_) = expr else {
        return false;
    };
    matches!(
        chain_root(expr),
        Some(Expr::Call(ExprCall { func, args, .. }))
            if args.is_empty() && path_is(&func, &["Modifier", "empty"])
    )
}

fn chain_has_boxed_builder(expr: &Expr) -> bool {
    let mut current = expr;
    while let Expr::MethodCall(call) = current {
        if BOXED_PURE_BUILDERS.contains(&call.method.to_string().as_str()) {
            return true;
        }
        current = &call.receiver;
    }
    false
}

fn rewrite_const_chain(expr: &Expr, ui_path: &TokenStream2) -> Option<Expr> {
    let mut count = 0;
    let mut current = expr;
    while let Expr::MethodCall(call) = current {
        if NON_CONST_PURE_BUILDERS.contains(&call.method.to_string().as_str()) {
            return None;
        }
        count += 1;
        if count > MAX_CONST_PACKED_BUILDERS {
            return None;
        }
        current = &call.receiver;
    }
    if count == 0 {
        return None;
    }
    let mut rewritten = expr.clone();
    let mut cursor = &mut rewritten;
    while let Expr::MethodCall(call) = cursor {
        cursor = &mut call.receiver;
    }
    *cursor = syn::parse_quote! { #ui_path::__ConstModifier::empty() };
    Some(rewritten)
}

/// Whether `expr` is `Modifier::empty()` followed by builders of
/// [`PURE_BUILDERS`] whose arguments are all constants.
fn is_constant_chain(expr: &Expr) -> bool {
    matches!(chain_builders(expr), Some((builders, true)) if builders > 0)
}

/// For `Modifier::empty()` followed by builders of [`PURE_BUILDERS`], how
/// many builders follow it and whether all their arguments are constants.
fn chain_builders(expr: &Expr) -> Option<(usize, bool)> {
    let mut current = expr;
    let mut builders = 0;
    let mut constant = true;
    loop {
        match current {
            Expr::MethodCall(ExprMethodCall {
                receiver,
                method,
                turbofish: None,
                args,
                ..
            }) if is_pure_builder(method) => {
                builders += 1;
                constant &= args.iter().all(is_constant);
                current = receiver;
            }
            Expr::Call(ExprCall { func, args, .. })
                if args.is_empty() && path_is(func, &["Modifier", "empty"]) =>
            {
                return Some((builders, constant));
            }
            _ => return None,
        }
    }
}

fn is_pure_builder(method: &syn::Ident) -> bool {
    PURE_BUILDERS.contains(&method.to_string().as_str())
}

/// For a chain of `Modifier::empty()` and [`PURE_BUILDERS`] that ends in at
/// least [`MIN_KEPT_TAIL`] builders given constants after one that is not:
/// cuts the chain before that tail, leaving `Modifier::empty()` and the
/// tail in `expr`, and returns the head before it. A builder appends its
/// element with `then`, so `head.then(tail)` is the chain.
fn take_constant_tail(expr: &mut Expr) -> Option<Expr> {
    let mut tail = 0;
    let mut current = &*expr;
    while let Expr::MethodCall(ExprMethodCall {
        receiver,
        method,
        turbofish: None,
        args,
        ..
    }) = current
        && is_pure_builder(method)
        && args.iter().all(is_constant)
    {
        tail += 1;
        current = receiver;
    }
    if tail < MIN_KEPT_TAIL || !matches!(chain_builders(current), Some((head, _)) if head > 0) {
        return None;
    }
    let mut cut = expr;
    for _ in 1..tail {
        let Expr::MethodCall(call) = cut else {
            return None;
        };
        cut = &mut call.receiver;
    }
    let Expr::MethodCall(innermost) = cut else {
        return None;
    };
    let root = chain_root(&innermost.receiver)?;
    Some(std::mem::replace(&mut *innermost.receiver, root))
}

/// The `Modifier::empty()` call a chain starts from.
fn chain_root(expr: &Expr) -> Option<Expr> {
    let mut current = expr;
    loop {
        match current {
            Expr::MethodCall(call) => current = &call.receiver,
            Expr::Call(_) => return Some(current.clone()),
            _ => return None,
        }
    }
}

/// Whether `expr` gives the same value each time it runs: a literal, a
/// negated one, a constant or a unit variant by its path, or a constructor
/// or a [`CONSTANT_CALLS`] function given constants.
fn is_constant(expr: &Expr) -> bool {
    match expr {
        Expr::Lit(_) => true,
        Expr::Unary(unary) => {
            matches!(unary.op, UnOp::Neg(_))
                && matches!(&*unary.expr, Expr::Lit(lit) if is_number(&lit.lit))
        }
        Expr::Paren(inner) => is_constant(&inner.expr),
        Expr::Group(inner) => is_constant(&inner.expr),
        Expr::Path(path) => path.qself.is_none() && is_constant_path(&path.path),
        Expr::Call(ExprCall { func, args, .. }) => {
            !args.is_empty()
                && args.iter().all(is_constant)
                && (is_constructor(func) || CONSTANT_CALLS.iter().any(|call| path_is(func, call)))
        }
        _ => false,
    }
}

fn is_number(lit: &Lit) -> bool {
    matches!(lit, Lit::Int(_) | Lit::Float(_))
}

/// A `const` or `static` named in upper case, or a unit struct or enum
/// variant named in upper camel case behind its type or module.
fn is_constant_path(path: &syn::Path) -> bool {
    let Some(last) = path.segments.last() else {
        return false;
    };
    let name = last.ident.to_string();
    is_constant_name(&name)
        || (path.segments.len() > 1 && name.starts_with(|c: char| c.is_ascii_uppercase()))
}

/// An upper-case name with a letter in it: a `const` or a `static`.
fn is_constant_name(name: &str) -> bool {
    name.chars().any(|c| c.is_ascii_uppercase())
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// A path whose last segment is in upper camel case: a tuple struct or an
/// enum variant, whose call builds a value from its arguments.
fn is_constructor(func: &Expr) -> bool {
    let Expr::Path(path) = func else {
        return false;
    };
    path.qself.is_none()
        && path.path.segments.last().is_some_and(|segment| {
            let name = segment.ident.to_string();
            name.starts_with(|c: char| c.is_ascii_uppercase()) && !is_constant_name(&name)
        })
}

/// Whether `func` is a path ending in `segments`.
fn path_is(func: &Expr, segments: &[&str]) -> bool {
    let Expr::Path(path) = func else {
        return false;
    };
    if path.qself.is_some() || path.path.segments.len() < segments.len() {
        return false;
    }
    path.path
        .segments
        .iter()
        .rev()
        .zip(segments.iter().rev())
        .all(|(segment, name)| segment.ident == name && segment.arguments.is_none())
}

#[cfg(test)]
#[path = "tests/constant_modifiers_tests.rs"]
mod tests;
