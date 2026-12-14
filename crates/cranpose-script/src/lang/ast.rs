use std::{collections::BTreeSet, rc::Rc};

use crate::error::ScriptError;

#[derive(Clone, Copy, Debug)]
pub(crate) enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum UnOp {
    Neg,
    Not,
}

#[derive(Clone, Debug)]
pub(crate) enum Expr {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Null,
    Var(String),
    List(Vec<Self>),
    Index(Box<Self>, Box<Self>),
    Unary(UnOp, Box<Self>),
    Binary(BinOp, Box<Self>, Box<Self>),
    Call(String, Vec<Self>),
    MethodCall(Box<Self>, String, Vec<Self>),
    Field(Box<Self>, String),
    Closure(Vec<String>, Rc<Vec<Stmt>>),
    If(Box<Self>, Vec<Stmt>, Vec<Stmt>),
}

#[derive(Clone, Debug)]
pub(crate) enum Stmt {
    Let(String, Expr),
    Assign(String, Expr),
    IndexAssign(String, Expr, Expr),
    Expr(Expr),
    If(Expr, Vec<Self>, Vec<Self>),
    While(Expr, Vec<Self>),
    ForRange(String, Expr, Expr, Vec<Self>),
    FnDef(String, Vec<String>, Vec<Self>),
    Return(Option<Expr>),
    Break,
    Continue,
}

/// Parsed, immutable CranScript program ready for repeated evaluation.
#[derive(Clone, Debug)]
pub struct ScriptProgram {
    pub(crate) stmts: Rc<Vec<Stmt>>,
}

impl ScriptProgram {
    pub(crate) fn from_stmts(stmts: Vec<Stmt>) -> Self {
        Self {
            stmts: Rc::new(stmts),
        }
    }

    /// Returns the number of top-level statements in this program.
    pub fn stmt_count(&self) -> usize {
        self.stmts.len()
    }

    /// Verifies that every direct PascalCase control call in the program is
    /// either locally bound or listed in `known_controls`, without executing
    /// any script code.
    pub fn check_controls(&self, known_controls: &[&str]) -> Result<(), ScriptError> {
        let mut names = ControlNames::default();
        names.visit_block(&self.stmts);
        for name in names.called.difference(&names.bound) {
            if !known_controls.contains(name) {
                return Err(ScriptError::UnknownControl((*name).to_string()));
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct ControlNames<'a> {
    bound: BTreeSet<&'a str>,
    called: BTreeSet<&'a str>,
}

impl<'a> ControlNames<'a> {
    fn visit_block(&mut self, body: &'a [Stmt]) {
        for stmt in body {
            match stmt {
                Stmt::FnDef(name, args, inner) => {
                    self.bound.insert(name);
                    self.bound.extend(args.iter().map(String::as_str));
                    self.visit_block(inner);
                }
                Stmt::Let(name, expr) | Stmt::Assign(name, expr) => {
                    self.bound.insert(name);
                    self.visit_expr(expr);
                }
                Stmt::Expr(expr) | Stmt::Return(Some(expr)) => self.visit_expr(expr),
                Stmt::IndexAssign(_, idx, val) => {
                    self.visit_expr(idx);
                    self.visit_expr(val);
                }
                Stmt::If(cond, then_b, else_b) => {
                    self.visit_expr(cond);
                    self.visit_block(then_b);
                    self.visit_block(else_b);
                }
                Stmt::While(cond, inner) => {
                    self.visit_expr(cond);
                    self.visit_block(inner);
                }
                Stmt::ForRange(_, start, end, inner) => {
                    self.visit_expr(start);
                    self.visit_expr(end);
                    self.visit_block(inner);
                }
                Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
            }
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Call(name, args) => {
                if name.starts_with(|c: char| c.is_ascii_uppercase()) {
                    self.called.insert(name);
                }
                for arg in args {
                    self.visit_expr(arg);
                }
            }
            Expr::MethodCall(recv, _, args) => {
                self.visit_expr(recv);
                for arg in args {
                    self.visit_expr(arg);
                }
            }
            Expr::List(items) => {
                for item in items {
                    self.visit_expr(item);
                }
            }
            Expr::Closure(params, body) => {
                self.bound.extend(params.iter().map(String::as_str));
                self.visit_block(body);
            }
            Expr::Unary(_, inner) | Expr::Field(inner, _) => self.visit_expr(inner),
            Expr::Index(lhs, rhs) | Expr::Binary(_, lhs, rhs) => {
                self.visit_expr(lhs);
                self.visit_expr(rhs);
            }
            Expr::If(cond, then_b, else_b) => {
                self.visit_expr(cond);
                self.visit_block(then_b);
                self.visit_block(else_b);
            }
            Expr::Var(_)
            | Expr::Int(_)
            | Expr::Float(_)
            | Expr::Str(_)
            | Expr::Bool(_)
            | Expr::Null => {}
        }
    }
}
