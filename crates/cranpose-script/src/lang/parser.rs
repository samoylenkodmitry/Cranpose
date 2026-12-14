use std::rc::Rc;

use super::{
    ast::{BinOp, Expr, ScriptProgram, Stmt, UnOp},
    lexer::{Tok, lex},
};
use crate::error::ScriptError;

/// Lexes and parses CranScript `source` into an immutable [`ScriptProgram`].
pub fn parse_program(source: &str) -> Result<ScriptProgram, ScriptError> {
    let toks = lex(source)?;
    let mut parser = Parser { toks, pos: 0 };
    let stmts = parser.parse_program()?;
    Ok(ScriptProgram::from_stmts(stmts))
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Tok {
        self.toks.get(self.pos).unwrap_or(&Tok::Eof)
    }

    fn next(&mut self) -> Tok {
        let tok = self.peek().clone();
        if self.pos < self.toks.len() {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, want: &Tok) -> bool {
        if self.peek() == want {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, want: &Tok) -> Result<(), ScriptError> {
        if self.eat(want) {
            Ok(())
        } else {
            Err(ScriptError::Parse(format!(
                "expected {want:?}, got {:?}",
                self.peek()
            )))
        }
    }

    fn expect_ident(&mut self) -> Result<String, ScriptError> {
        match self.next() {
            Tok::Ident(name) => Ok(name),
            other => Err(ScriptError::Parse(format!(
                "expected identifier, got {other:?}"
            ))),
        }
    }

    fn parse_program(&mut self) -> Result<Vec<Stmt>, ScriptError> {
        let mut stmts = Vec::new();
        while *self.peek() != Tok::Eof {
            while self.eat(&Tok::Semi) {}
            if *self.peek() == Tok::Eof {
                break;
            }
            stmts.push(self.parse_stmt()?);
        }
        Ok(stmts)
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, ScriptError> {
        self.expect(&Tok::LBrace)?;
        let mut stmts = Vec::new();
        while *self.peek() != Tok::RBrace && *self.peek() != Tok::Eof {
            while self.eat(&Tok::Semi) {}
            if *self.peek() == Tok::RBrace {
                break;
            }
            stmts.push(self.parse_stmt()?);
        }
        self.expect(&Tok::RBrace)?;
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ScriptError> {
        match self.peek().clone() {
            Tok::KwLet => self.parse_let(),
            Tok::KwFn => self.parse_fn_def(),
            Tok::KwIf => self.parse_if_stmt(),
            Tok::KwWhile => self.parse_while(),
            Tok::KwFor => self.parse_for(),
            Tok::KwReturn => self.parse_return(),
            Tok::KwBreak => {
                self.next();
                self.eat(&Tok::Semi);
                Ok(Stmt::Break)
            }
            Tok::KwContinue => {
                self.next();
                self.eat(&Tok::Semi);
                Ok(Stmt::Continue)
            }
            Tok::Ident(name) => self.parse_ident_stmt(name),
            _ => {
                let expr = self.parse_expr()?;
                self.eat(&Tok::Semi);
                Ok(Stmt::Expr(expr))
            }
        }
    }

    fn parse_let(&mut self) -> Result<Stmt, ScriptError> {
        self.next();
        let name = self.expect_ident()?;
        self.expect(&Tok::Eq)?;
        let expr = self.parse_expr()?;
        self.eat(&Tok::Semi);
        Ok(Stmt::Let(name, expr))
    }

    fn parse_fn_def(&mut self) -> Result<Stmt, ScriptError> {
        self.next();
        let name = self.expect_ident()?;
        self.expect(&Tok::LParen)?;
        let mut params = Vec::new();
        while *self.peek() != Tok::RParen && *self.peek() != Tok::Eof {
            params.push(self.expect_ident()?);
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(&Tok::RParen)?;
        let body = self.parse_block()?;
        Ok(Stmt::FnDef(name, params, body))
    }

    fn parse_if_stmt(&mut self) -> Result<Stmt, ScriptError> {
        self.next();
        let cond = self.parse_expr()?;
        let then_b = self.parse_block()?;
        let else_b = if self.eat(&Tok::KwElse) {
            if *self.peek() == Tok::KwIf {
                vec![self.parse_stmt()?]
            } else {
                self.parse_block()?
            }
        } else {
            Vec::new()
        };
        Ok(Stmt::If(cond, then_b, else_b))
    }

    fn parse_while(&mut self) -> Result<Stmt, ScriptError> {
        self.next();
        let cond = self.parse_expr()?;
        let body = self.parse_block()?;
        Ok(Stmt::While(cond, body))
    }

    fn parse_for(&mut self) -> Result<Stmt, ScriptError> {
        self.next();
        let var = self.expect_ident()?;
        self.expect(&Tok::KwIn)?;
        let start = self.parse_expr()?;
        self.expect(&Tok::DotDot)?;
        let end = self.parse_expr()?;
        let body = self.parse_block()?;
        Ok(Stmt::ForRange(var, start, end, body))
    }

    fn parse_return(&mut self) -> Result<Stmt, ScriptError> {
        self.next();
        if matches!(self.peek(), Tok::Semi | Tok::RBrace | Tok::Eof) {
            self.eat(&Tok::Semi);
            Ok(Stmt::Return(None))
        } else {
            let expr = self.parse_expr()?;
            self.eat(&Tok::Semi);
            Ok(Stmt::Return(Some(expr)))
        }
    }

    fn parse_ident_stmt(&mut self, name: String) -> Result<Stmt, ScriptError> {
        if let Some(op) = compound_assign_op(self.toks.get(self.pos + 1)) {
            self.pos += 2;
            let rhs = self.parse_expr()?;
            self.eat(&Tok::Semi);
            let lhs = Expr::Var(name.clone());
            return Ok(Stmt::Assign(
                name,
                Expr::Binary(op, Box::new(lhs), Box::new(rhs)),
            ));
        }
        if self.toks.get(self.pos + 1) == Some(&Tok::Eq) {
            self.pos += 2;
            let expr = self.parse_expr()?;
            self.eat(&Tok::Semi);
            return Ok(Stmt::Assign(name, expr));
        }
        if self.toks.get(self.pos + 1) == Some(&Tok::LBracket)
            && let Some(stmt) = self.try_parse_index_assign(&name)?
        {
            return Ok(stmt);
        }
        let expr = self.parse_expr()?;
        self.eat(&Tok::Semi);
        Ok(Stmt::Expr(expr))
    }

    fn try_parse_index_assign(&mut self, name: &str) -> Result<Option<Stmt>, ScriptError> {
        let save = self.pos;
        self.pos += 2;
        let idx = self.parse_expr()?;
        if self.eat(&Tok::RBracket) {
            if self.eat(&Tok::Eq) {
                let val = self.parse_expr()?;
                self.eat(&Tok::Semi);
                return Ok(Some(Stmt::IndexAssign(name.to_string(), idx, val)));
            }
            if let Some(op) = compound_assign_op(Some(self.peek())) {
                self.next();
                let rhs = self.parse_expr()?;
                self.eat(&Tok::Semi);
                let cur = Expr::Index(Box::new(Expr::Var(name.to_string())), Box::new(idx.clone()));
                return Ok(Some(Stmt::IndexAssign(
                    name.to_string(),
                    idx,
                    Expr::Binary(op, Box::new(cur), Box::new(rhs)),
                )));
            }
        }
        self.pos = save;
        Ok(None)
    }

    fn parse_expr(&mut self) -> Result<Expr, ScriptError> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr, ScriptError> {
        let mut lhs = self.parse_and()?;
        while self.eat(&Tok::OrOr) {
            lhs = Expr::Binary(BinOp::Or, Box::new(lhs), Box::new(self.parse_and()?));
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Expr, ScriptError> {
        let mut lhs = self.parse_bitor()?;
        while self.eat(&Tok::AndAnd) {
            lhs = Expr::Binary(BinOp::And, Box::new(lhs), Box::new(self.parse_bitor()?));
        }
        Ok(lhs)
    }

    fn parse_bitor(&mut self) -> Result<Expr, ScriptError> {
        let mut lhs = self.parse_bitxor()?;
        while self.eat(&Tok::Pipe) {
            lhs = Expr::Binary(BinOp::BitOr, Box::new(lhs), Box::new(self.parse_bitxor()?));
        }
        Ok(lhs)
    }

    fn parse_bitxor(&mut self) -> Result<Expr, ScriptError> {
        let mut lhs = self.parse_bitand()?;
        while self.eat(&Tok::Caret) {
            lhs = Expr::Binary(BinOp::BitXor, Box::new(lhs), Box::new(self.parse_bitand()?));
        }
        Ok(lhs)
    }

    fn parse_bitand(&mut self) -> Result<Expr, ScriptError> {
        let mut lhs = self.parse_eq()?;
        while self.eat(&Tok::Amp) {
            lhs = Expr::Binary(BinOp::BitAnd, Box::new(lhs), Box::new(self.parse_eq()?));
        }
        Ok(lhs)
    }

    fn parse_eq(&mut self) -> Result<Expr, ScriptError> {
        let mut lhs = self.parse_cmp()?;
        loop {
            let op = match self.peek() {
                Tok::EqEq => BinOp::Eq,
                Tok::BangEq => BinOp::Ne,
                _ => break,
            };
            self.next();
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(self.parse_cmp()?));
        }
        Ok(lhs)
    }

    fn parse_cmp(&mut self) -> Result<Expr, ScriptError> {
        let mut lhs = self.parse_shift()?;
        loop {
            let op = match self.peek() {
                Tok::Lt => BinOp::Lt,
                Tok::Le => BinOp::Le,
                Tok::Gt => BinOp::Gt,
                Tok::Ge => BinOp::Ge,
                _ => break,
            };
            self.next();
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(self.parse_shift()?));
        }
        Ok(lhs)
    }

    fn parse_shift(&mut self) -> Result<Expr, ScriptError> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = match self.peek() {
                Tok::Shl => BinOp::Shl,
                Tok::Shr => BinOp::Shr,
                _ => break,
            };
            self.next();
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(self.parse_add()?));
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<Expr, ScriptError> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => break,
            };
            self.next();
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(self.parse_mul()?));
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<Expr, ScriptError> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Mod,
                _ => break,
            };
            self.next();
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(self.parse_unary()?));
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, ScriptError> {
        if self.eat(&Tok::Minus) {
            return Ok(Expr::Unary(UnOp::Neg, Box::new(self.parse_unary()?)));
        }
        if self.eat(&Tok::Bang) {
            return Ok(Expr::Unary(UnOp::Not, Box::new(self.parse_unary()?)));
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Expr, ScriptError> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.eat(&Tok::LBracket) {
                let idx = self.parse_expr()?;
                self.expect(&Tok::RBracket)?;
                expr = Expr::Index(Box::new(expr), Box::new(idx));
            } else if self.eat(&Tok::Dot) {
                let member = self.expect_ident()?;
                if self.eat(&Tok::LParen) {
                    let args = self.parse_arg_list(&Tok::RParen)?;
                    expr = Expr::MethodCall(Box::new(expr), member, args);
                } else {
                    expr = Expr::Field(Box::new(expr), member);
                }
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_arg_list(&mut self, closing: &Tok) -> Result<Vec<Expr>, ScriptError> {
        let mut args = Vec::new();
        while self.peek() != closing && *self.peek() != Tok::Eof {
            args.push(self.parse_expr()?);
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(closing)?;
        Ok(args)
    }

    fn parse_closure_body(&mut self) -> Result<Rc<Vec<Stmt>>, ScriptError> {
        let body = if *self.peek() == Tok::LBrace {
            self.parse_block()?
        } else {
            vec![Stmt::Expr(self.parse_expr()?)]
        };
        Ok(Rc::new(body))
    }

    fn parse_primary(&mut self) -> Result<Expr, ScriptError> {
        match self.next() {
            Tok::Int(v) => Ok(Expr::Int(v)),
            Tok::Float(v) => Ok(Expr::Float(v)),
            Tok::Str(s) => Ok(Expr::Str(s)),
            Tok::KwTrue => Ok(Expr::Bool(true)),
            Tok::KwFalse => Ok(Expr::Bool(false)),
            Tok::KwNull => Ok(Expr::Null),
            Tok::LParen => self.parse_grouped_expr(),
            Tok::LBracket => Ok(Expr::List(self.parse_arg_list(&Tok::RBracket)?)),
            Tok::OrOr => Ok(Expr::Closure(Vec::new(), self.parse_closure_body()?)),
            Tok::Pipe => self.parse_closure_expr(),
            Tok::KwIf => self.parse_if_expr(),
            Tok::Ident(name) => self.parse_ident_expr(name),
            other => Err(ScriptError::Parse(format!("unexpected token {other:?}"))),
        }
    }

    fn parse_grouped_expr(&mut self) -> Result<Expr, ScriptError> {
        let expr = self.parse_expr()?;
        self.expect(&Tok::RParen)?;
        Ok(expr)
    }

    fn parse_closure_expr(&mut self) -> Result<Expr, ScriptError> {
        let mut params = Vec::new();
        while *self.peek() != Tok::Pipe && *self.peek() != Tok::Eof {
            params.push(self.expect_ident()?);
            if !self.eat(&Tok::Comma) {
                break;
            }
        }
        self.expect(&Tok::Pipe)?;
        Ok(Expr::Closure(params, self.parse_closure_body()?))
    }

    fn parse_if_expr(&mut self) -> Result<Expr, ScriptError> {
        let cond = self.parse_expr()?;
        let then_b = self.parse_block()?;
        let else_b = if self.eat(&Tok::KwElse) {
            if *self.peek() == Tok::KwIf {
                vec![Stmt::Expr(self.parse_primary()?)]
            } else {
                self.parse_block()?
            }
        } else {
            Vec::new()
        };
        Ok(Expr::If(Box::new(cond), then_b, else_b))
    }

    fn parse_ident_expr(&mut self, name: String) -> Result<Expr, ScriptError> {
        if self.eat(&Tok::LParen) {
            let args = self.parse_arg_list(&Tok::RParen)?;
            Ok(Expr::Call(name, args))
        } else {
            Ok(Expr::Var(name))
        }
    }
}

const fn compound_assign_op(tok: Option<&Tok>) -> Option<BinOp> {
    match tok {
        Some(Tok::PlusEq) => Some(BinOp::Add),
        Some(Tok::MinusEq) => Some(BinOp::Sub),
        Some(Tok::StarEq) => Some(BinOp::Mul),
        Some(Tok::SlashEq) => Some(BinOp::Div),
        _ => None,
    }
}
