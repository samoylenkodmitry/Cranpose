// Modifier closures beside the values that they captured.
//
// Each recomposition makes the closures of its modifiers again. Rust cannot
// compare two closures, so a node cannot tell that a new one draws what the
// one before drew. A closure literal does the same as an earlier run of the
// same literal when it captured equal values. The macro finds the variables
// that such a literal captures and passes their values beside it:
// `modifier.draw_behind(move |scope| scope.draw_rect(Brush::solid(color)))`
// becomes `modifier.__draw_behind_captured((color's value,), move |scope| ..)`.
// A captured value that is not `Copy` and `PartialEq` compares as changed.
//
// A literal keeps its plain call when the macro cannot name all that it
// captures: an unknown macro in it hides what it reads.

use std::collections::BTreeSet;

use proc_macro2::{Ident, Span, TokenStream as TokenStream2, TokenTree};
use quote::quote_spanned;
use syn::{
    Expr, ExprClosure, ExprMethodCall, FnArg, Pat, Stmt, Type,
    parse::Parser,
    punctuated::Punctuated,
    visit::{self, Visit},
    visit_mut::{self, VisitMut},
};

// Each builder of `Modifier` that takes a closure alone, and the one that
// takes the closure's captures first.
const CLOSURE_BUILDERS: &[(&str, &str)] = &[
    ("draw_behind", "__draw_behind_captured"),
    ("draw_with_content", "__draw_with_content_captured"),
];

// The widest tuple that has a comparison.
const MAX_CAPTURES: usize = 12;

// Passes the captures of each modifier closure literal in `func` beside it.
// It reads the function as its author wrote it: later passes move parameters
// and wrap closures.
pub(crate) fn pass_closure_captures(mut func: syn::ItemFn) -> syn::ItemFn {
    // A hot patch changes what a closure does and leaves its captures equal.
    if cfg!(feature = "hot-reload") {
        return func;
    }
    let mut hidden = MacroNames(BTreeSet::new());
    hidden.visit_block(&func.block);
    let mut params = Vec::new();
    for input in &func.sig.inputs {
        match input {
            FnArg::Receiver(input) => {
                params.push((Ident::from(input.self_token), Binding::Value));
            }
            FnArg::Typed(input) => bind(&mut params, &input.pat, binding_of_type(&input.ty)),
        }
    }
    let mut walk = CaptureWalk {
        hidden: hidden.0,
        scopes: vec![params],
        uses: None,
    };
    walk.visit_block_mut(&mut func.block);
    func
}

// The names that a block or a function binds, in their order.
type Scope = Vec<(Ident, Binding)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Binding {
    Modifier,
    Value,
    // A value whose type the compiler may learn only from a later use. A
    // comparison would ask for its type too early.
    Unsettled,
}

// What the closure literal that the walk is in reads from outside.
struct ClosureUses {
    // The scopes below this one lie outside the closure.
    floor: usize,
    places: Vec<Expr>,
    // The closure reads something that no place names.
    opaque: bool,
}

struct CaptureWalk {
    // The names in the arguments of the function's macros, which may bind
    // them.
    hidden: BTreeSet<String>,
    scopes: Vec<Scope>,
    uses: Option<ClosureUses>,
}

impl CaptureWalk {
    fn in_scope(&mut self, walk: impl FnOnce(&mut Self)) {
        self.scopes.push(Vec::new());
        walk(self);
        self.scopes.pop();
    }

    fn bind(&mut self, pat: &Pat, binding: Binding) {
        let scope = self.scopes.last_mut().expect("the function's scope");
        bind(scope, pat, binding);
    }

    // The depth of the scope that binds `name`, the name there and what it
    // binds.
    fn lookup(&self, name: &Ident) -> Option<(usize, &Ident, Binding)> {
        let scopes = self.scopes.iter().enumerate().rev();
        scopes.into_iter().find_map(|(depth, scope)| {
            let (bound, binding) = scope.iter().rev().find(|(bound, _)| bound == name)?;
            Some((depth, bound, *binding))
        })
    }

    fn is_modifier(&self, expr: &Expr) -> bool {
        match expr {
            Expr::MethodCall(call) => self.is_modifier(&call.receiver),
            Expr::Paren(inner) => self.is_modifier(&inner.expr),
            Expr::Group(inner) => self.is_modifier(&inner.expr),
            Expr::Call(call) => call.args.is_empty() && ends_in(&call.func, &["Modifier", "empty"]),
            Expr::Path(path) => {
                let bound = path.path.get_ident().and_then(|name| self.lookup(name));
                matches!(bound, Some((_, _, Binding::Modifier)))
            }
            _ => false,
        }
    }

    // What a pattern that takes the value of `init` binds.
    fn binding_of_value(&self, init: &Expr) -> Binding {
        if self.is_modifier(init) {
            Binding::Modifier
        } else if settles_late(init) {
            Binding::Unsettled
        } else {
            Binding::Value
        }
    }

    // The places that `closure` captures, or `None` when it reads something
    // that no place names.
    fn captures(&mut self, closure: &mut ExprClosure) -> Option<Vec<Expr>> {
        self.uses = Some(ClosureUses {
            floor: self.scopes.len(),
            places: Vec::new(),
            opaque: false,
        });
        self.visit_expr_closure_mut(closure);
        let uses = self.uses.take()?;
        (!uses.opaque).then_some(uses.places)
    }

    // Notes that the closure reads `place`, a variable or fields of one, or
    // calls it.
    fn read(&mut self, place: &Expr, called: bool) {
        let Some(root) = place_root(place) else {
            return;
        };
        let bound = self
            .lookup(root)
            .map(|(depth, _, binding)| (depth, binding));
        let hidden = self.hidden.contains(&root.to_string());
        let Some(uses) = &mut self.uses else {
            return;
        };
        match bound {
            Some((depth, _)) if depth >= uses.floor => {}
            Some((_, Binding::Unsettled)) => uses.opaque = true,
            Some(_) if root == "self" => uses.opaque = true,
            Some(_) => {
                if !uses.places.iter().any(|held| covers(held, place)) {
                    uses.places.retain(|held| !covers(place, held));
                    uses.places.push(place.clone());
                }
            }
            // A constant, a static or a called function of the module. Any
            // other name comes from a binding that the walk cannot see.
            None => {
                let named_as_variable = !root
                    .to_string()
                    .starts_with(|first: char| first.is_uppercase());
                uses.opaque |= hidden || (named_as_variable && !called);
            }
        }
    }

    // Notes that the closure reads what the walk cannot name.
    fn hide(&mut self) {
        if let Some(uses) = &mut self.uses {
            uses.opaque = true;
        }
    }

    // Reads the elements of a `vec!`. Any other macro hides what it reads.
    fn read_macro(&mut self, call: &syn::Macro) {
        let elements = Punctuated::<Expr, syn::Token![,]>::parse_terminated;
        match elements.parse2(call.tokens.clone()) {
            Ok(elements) if call.path.is_ident("vec") => {
                for mut element in elements {
                    self.visit_expr_mut(&mut element);
                }
            }
            _ => self.hide(),
        }
    }

    fn pass_captures(&mut self, call: &mut ExprMethodCall) {
        let Some((_, captured)) = CLOSURE_BUILDERS
            .iter()
            .find(|(name, _)| call.method == name)
        else {
            return;
        };
        if call.turbofish.is_some() || !self.is_modifier(&call.receiver) {
            return;
        }
        let Some(Expr::Closure(closure)) = call.args.first_mut() else {
            return;
        };
        let Some(places) = self.captures(closure) else {
            return;
        };
        // A closure that captures nothing tells so by its size.
        if places.is_empty() || places.len() > MAX_CAPTURES {
            return;
        }
        let Some(ui_path) = crate::ui_crate_path() else {
            return;
        };
        let kept = places.iter().map(|place| {
            // The compiler points at the variable's own name when it cannot
            // tell its type here.
            let declared = place_root(place).and_then(|root| self.lookup(root));
            let span = declared.map_or_else(Span::call_site, |(_, name, _)| {
                name.span().resolved_at(Span::call_site())
            });
            quote_spanned!(span=> (&#ui_path::captures::Captured(&#place)).kept(),)
        });
        let captures = syn::parse_quote! {
            {
                #[allow(unused_imports)]
                use #ui_path::captures::{Compared as _, Uncompared as _};
                (#(#kept)*)
            }
        };
        call.method = Ident::new(captured, call.method.span());
        call.args.insert(0, captures);
    }
}

impl VisitMut for CaptureWalk {
    fn visit_item_mut(&mut self, _: &mut syn::Item) {}

    fn visit_block_mut(&mut self, block: &mut syn::Block) {
        self.in_scope(|walk| visit_mut::visit_block_mut(walk, block));
    }

    fn visit_local_mut(&mut self, local: &mut syn::Local) {
        let mut binding = match typed(&local.pat) {
            Some(ty) => binding_of_type(ty),
            None => Binding::Unsettled,
        };
        if let Some(init) = &mut local.init {
            self.visit_expr_mut(&mut init.expr);
            if let Some((_, diverge)) = &mut init.diverge {
                self.visit_expr_mut(diverge);
            }
            if typed(&local.pat).is_none() {
                binding = self.binding_of_value(&init.expr);
            }
        }
        self.bind(&local.pat, binding);
    }

    fn visit_stmt_mut(&mut self, stmt: &mut Stmt) {
        if let Stmt::Macro(_) = stmt {
            self.hide();
            return;
        }
        visit_mut::visit_stmt_mut(self, stmt);
    }

    fn visit_expr_closure_mut(&mut self, closure: &mut ExprClosure) {
        self.in_scope(|walk| {
            for input in &closure.inputs {
                walk.bind(input, typed(input).map_or(Binding::Value, binding_of_type));
            }
            walk.visit_expr_mut(&mut closure.body);
        });
    }

    fn visit_expr_match_mut(&mut self, choice: &mut syn::ExprMatch) {
        self.visit_expr_mut(&mut choice.expr);
        let binding = self.binding_of_value(&choice.expr);
        for arm in &mut choice.arms {
            self.in_scope(|walk| {
                walk.bind(&arm.pat, binding);
                visit_mut::visit_arm_mut(walk, arm);
            });
        }
    }

    fn visit_expr_for_loop_mut(&mut self, each: &mut syn::ExprForLoop) {
        self.visit_expr_mut(&mut each.expr);
        let binding = self.binding_of_value(&each.expr);
        self.in_scope(|walk| {
            walk.bind(&each.pat, binding);
            walk.visit_block_mut(&mut each.body);
        });
    }

    fn visit_expr_if_mut(&mut self, branch: &mut syn::ExprIf) {
        self.in_scope(|walk| {
            walk.visit_expr_mut(&mut branch.cond);
            walk.visit_block_mut(&mut branch.then_branch);
        });
        if let Some((_, otherwise)) = &mut branch.else_branch {
            self.visit_expr_mut(otherwise);
        }
    }

    fn visit_expr_while_mut(&mut self, repeat: &mut syn::ExprWhile) {
        self.in_scope(|walk| {
            walk.visit_expr_mut(&mut repeat.cond);
            walk.visit_block_mut(&mut repeat.body);
        });
    }

    fn visit_expr_let_mut(&mut self, condition: &mut syn::ExprLet) {
        self.visit_expr_mut(&mut condition.expr);
        let binding = self.binding_of_value(&condition.expr);
        self.bind(&condition.pat, binding);
    }

    fn visit_expr_mut(&mut self, expr: &mut Expr) {
        match expr {
            Expr::Macro(call) => self.read_macro(&call.mac),
            // The place that it reads may not be readable outside the block.
            Expr::Unsafe(_) if self.uses.is_some() => self.hide(),
            Expr::Path(_) | Expr::Field(_) if place_root(expr).is_some() => self.read(expr, false),
            Expr::Call(call) if place_root(&call.func).is_some() => {
                self.read(&call.func, true);
                for arg in &mut call.args {
                    self.visit_expr_mut(arg);
                }
            }
            Expr::MethodCall(call) if self.uses.is_none() => {
                visit_mut::visit_expr_method_call_mut(self, call);
                self.pass_captures(call);
            }
            _ => visit_mut::visit_expr_mut(self, expr),
        }
    }
}

// The variable at the root of `place`: a name, or fields of one.
fn place_root(place: &Expr) -> Option<&Ident> {
    match place {
        Expr::Path(path) if path.qself.is_none() => path.path.get_ident(),
        Expr::Field(field) => place_root(&field.base),
        _ => None,
    }
}

// Whether `place` is `whole` or a field in it.
fn covers(whole: &Expr, place: &Expr) -> bool {
    is_place(whole, place) || matches!(place, Expr::Field(field) if covers(whole, &field.base))
}

fn is_place(left: &Expr, right: &Expr) -> bool {
    match (left, right) {
        (Expr::Field(left), Expr::Field(right)) => {
            left.member == right.member && is_place(&left.base, &right.base)
        }
        (Expr::Path(left), Expr::Path(right)) => left.path.get_ident() == right.path.get_ident(),
        _ => false,
    }
}

fn typed(pat: &Pat) -> Option<&Type> {
    match pat {
        Pat::Type(typed) => Some(&typed.ty),
        _ => None,
    }
}

fn binding_of_type(ty: &Type) -> Binding {
    struct Inferred(bool);
    impl<'ast> Visit<'ast> for Inferred {
        fn visit_type_infer(&mut self, _: &'ast syn::TypeInfer) {
            self.0 = true;
        }
    }
    let mut inferred = Inferred(false);
    inferred.visit_type(ty);
    match ty {
        _ if inferred.0 => Binding::Unsettled,
        Type::Path(path) if last_is(&path.path, "Modifier") => Binding::Modifier,
        _ => Binding::Value,
    }
}

fn last_is(path: &syn::Path, name: &str) -> bool {
    path.segments
        .last()
        .is_some_and(|segment| segment.ident == name)
}

// The calls whose type their caller chooses.
const CALLER_TYPED: &[&str] = &[
    "collect",
    "default",
    "deserialize",
    "downcast",
    "downcast_mut",
    "downcast_ref",
    "from_bytes",
    "from_iter",
    "from_reader",
    "from_slice",
    "from_str",
    "from_value",
    "into",
    "parse",
    "partition",
    "product",
    "sum",
    "try_collect",
    "try_from",
    "try_into",
    "unzip",
];

// Whether the type of `init` may follow from a later use of its value.
fn settles_late(init: &Expr) -> bool {
    struct Late(bool);
    impl<'ast> Visit<'ast> for Late {
        fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
            self.0 |=
                call.turbofish.is_none() && CALLER_TYPED.iter().any(|name| call.method == name);
            visit::visit_expr_method_call(self, call);
        }

        fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
            let last = path.path.segments.last();
            self.0 |= last.is_some_and(|last| {
                last.arguments.is_none()
                    && (last.ident == "None" || CALLER_TYPED.iter().any(|name| last.ident == name))
            });
        }
    }
    let mut late = Late(false);
    late.visit_expr(init);
    late.0
}

// Whether `func` is a path that ends in `segments`.
fn ends_in(func: &Expr, segments: &[&str]) -> bool {
    let Expr::Path(path) = func else {
        return false;
    };
    path.qself.is_none()
        && path.path.segments.len() >= segments.len()
        && path
            .path
            .segments
            .iter()
            .rev()
            .zip(segments.iter().rev())
            .all(|(segment, name)| segment.ident == name && segment.arguments.is_none())
}

fn bind(scope: &mut Scope, pat: &Pat, binding: Binding) {
    struct Names<'a>(&'a mut Scope, Binding);
    impl<'ast> Visit<'ast> for Names<'_> {
        fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
            self.0.push((pat.ident.clone(), self.1));
            visit::visit_pat_ident(self, pat);
        }
    }
    Names(scope, binding).visit_pat(pat);
}

// The names in the arguments of macros.
struct MacroNames(BTreeSet<String>);

impl MacroNames {
    fn take(&mut self, tokens: TokenStream2) {
        for token in tokens {
            match token {
                TokenTree::Ident(ident) => {
                    self.0.insert(ident.to_string());
                }
                TokenTree::Group(group) => self.take(group.stream()),
                TokenTree::Punct(_) | TokenTree::Literal(_) => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for MacroNames {
    fn visit_macro(&mut self, call: &'ast syn::Macro) {
        if !call.path.is_ident("vec") {
            self.take(call.tokens.clone());
        }
    }
}
