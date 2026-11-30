use proc_macro2::TokenStream as TokenStream2;
use quote::quote_spanned;
use syn::{Block, Expr, ExprLit, Item, Lit, visit_mut::VisitMut};

struct Wrapper<'a> {
    path: &'a TokenStream2,
}

impl VisitMut for Wrapper<'_> {
    fn visit_expr_mut(&mut self, expr: &mut Expr) {
        let Expr::Lit(ExprLit { lit, .. }) = expr else {
            return syn::visit_mut::visit_expr_mut(self, expr);
        };
        if !matches!(
            lit,
            Lit::Str(_) | Lit::Bool(_) | Lit::Char(_) | Lit::Int(_) | Lit::Float(_)
        ) {
            return;
        }
        let path = self.path;
        *expr = syn::parse2(quote_spanned! { lit.span() =>
            #path::hot_patch::literal(
                concat!(file!(), ":", line!(), ":", column!()),
                #lit,
                stringify!(#lit),
            )
        })
        .expect("a literal wrapper is a valid expression");
    }

    fn visit_item_mut(&mut self, _item: &mut Item) {}
}

/// Wraps supported literals in a composable body with live patch lookups.
pub(crate) fn wrap(path: &TokenStream2, block: &mut Block) {
    Wrapper { path }.visit_block_mut(block);
}

#[cfg(test)]
#[path = "tests/hot_literals.rs"]
mod tests;
