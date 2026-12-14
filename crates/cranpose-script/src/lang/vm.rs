use std::{cell::Cell, rc::Rc};

use super::ast::{BinOp, Expr, ScriptProgram, Stmt, UnOp};
use crate::{
    error::ScriptError,
    host::ScriptHost,
    value::{ScriptClosure, ScriptFuncDef, ScriptValue},
};

const MAX_CALL_DEPTH: usize = 64;

/// Shared execution step counter enforcing sandboxed step limits across a
/// composition frame or event callback and all nested closures it invokes.
#[derive(Clone, Debug)]
pub struct StepBudget {
    limit: usize,
    used: Rc<Cell<usize>>,
}

impl StepBudget {
    /// Creates a fresh step budget allowing at most `limit` VM steps.
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            used: Rc::new(Cell::new(0)),
        }
    }

    /// Returns the number of VM steps consumed so far.
    pub fn used(&self) -> usize {
        self.used.get()
    }

    /// Returns the maximum step limit configured on this budget.
    pub const fn limit(&self) -> usize {
        self.limit
    }

    fn tick(&self) -> Result<(), ScriptError> {
        let next = self.used.get().saturating_add(1);
        self.used.set(next);
        if next > self.limit {
            return Err(ScriptError::StepLimitExceeded { limit: self.limit });
        }
        Ok(())
    }
}

/// Evaluates `program` against `host` under `budget`, invoking `App()` when
/// defined at top level.
pub fn exec_program(
    program: &ScriptProgram,
    budget: &StepBudget,
    host: &mut dyn ScriptHost,
) -> Result<ScriptValue, ScriptError> {
    let mut vm = Vm::new(budget.clone());
    let flow = vm.exec_block(&program.stmts, false, host)?;
    if vm.funcs.iter().any(|func| func.name == "App") {
        return vm.eval_call("App", &[], host);
    }
    Ok(flow.into_value())
}

/// Invokes a captured [`ScriptClosure`] against `host` under `budget`.
pub fn invoke_closure(
    closure: &ScriptClosure,
    args: &[ScriptValue],
    budget: &StepBudget,
    host: &mut dyn ScriptHost,
) -> Result<ScriptValue, ScriptError> {
    let mut vm = Vm::new(budget.clone());
    vm.funcs.clone_from(&closure.funcs);
    vm.scopes = vec![closure.captured.clone()];
    let mut frame = Vec::with_capacity(closure.params.len());
    for (index, param) in closure.params.iter().enumerate() {
        frame.push((
            param.clone(),
            args.get(index).cloned().unwrap_or(ScriptValue::Null),
        ));
    }
    vm.scopes.push(frame);
    let flow = vm.exec_block(&closure.body, false, host)?;
    Ok(flow.into_value())
}

enum Flow {
    Normal(ScriptValue),
    Return(ScriptValue),
    Break,
    Continue,
}

impl Flow {
    fn into_value(self) -> ScriptValue {
        match self {
            Self::Normal(v) | Self::Return(v) => v,
            Self::Break | Self::Continue => ScriptValue::Null,
        }
    }
}

struct Vm {
    scopes: Vec<Vec<(String, ScriptValue)>>,
    funcs: Vec<ScriptFuncDef>,
    budget: StepBudget,
    depth: usize,
}

impl Vm {
    fn new(budget: StepBudget) -> Self {
        let mut vm = Self {
            scopes: vec![Vec::new()],
            funcs: Vec::new(),
            budget,
            depth: 0,
        };
        vm.set_local("PI".to_string(), ScriptValue::Float(std::f64::consts::PI));
        vm.set_local("pi".to_string(), ScriptValue::Float(std::f64::consts::PI));
        vm.set_local("TAU".to_string(), ScriptValue::Float(std::f64::consts::TAU));
        vm
    }

    fn capture_env(&self) -> Vec<(String, ScriptValue)> {
        let mut flat: Vec<(String, ScriptValue)> = Vec::new();
        for scope in &self.scopes {
            for (key, value) in scope {
                if let Some((_, slot)) = flat.iter_mut().find(|(name, _)| name == key) {
                    *slot = value.clone();
                } else {
                    flat.push((key.clone(), value.clone()));
                }
            }
        }
        flat
    }

    fn set_local(&mut self, name: String, value: ScriptValue) {
        if let Some(top) = self.scopes.last_mut() {
            if let Some((_, slot)) = top.iter_mut().find(|(n, _)| n == &name) {
                *slot = value;
            } else {
                top.push((name, value));
            }
        }
    }

    fn assign_var(&mut self, name: &str, value: ScriptValue) {
        for scope in self.scopes.iter_mut().rev() {
            if let Some((_, slot)) = scope.iter_mut().find(|(n, _)| n == name) {
                *slot = value;
                return;
            }
        }
        self.set_local(name.to_string(), value);
    }

    fn lookup_var(&self, name: &str) -> Option<ScriptValue> {
        for scope in self.scopes.iter().rev() {
            if let Some((_, val)) = scope.iter().find(|(n, _)| n == name) {
                return Some(val.clone());
            }
        }
        None
    }

    fn exec_block(
        &mut self,
        stmts: &[Stmt],
        new_scope: bool,
        host: &mut dyn ScriptHost,
    ) -> Result<Flow, ScriptError> {
        if new_scope {
            self.scopes.push(Vec::new());
        }
        let mut last = ScriptValue::Null;
        for stmt in stmts {
            match self.exec_stmt(stmt, host)? {
                Flow::Normal(val) => last = val,
                other => {
                    if new_scope {
                        self.scopes.pop();
                    }
                    return Ok(other);
                }
            }
        }
        if new_scope {
            self.scopes.pop();
        }
        Ok(Flow::Normal(last))
    }

    fn exec_stmt(&mut self, stmt: &Stmt, host: &mut dyn ScriptHost) -> Result<Flow, ScriptError> {
        self.budget.tick()?;
        match stmt {
            Stmt::Let(name, expr) => {
                let val = self.eval(expr, host)?;
                self.set_local(name.clone(), val);
                Ok(Flow::Normal(ScriptValue::Null))
            }
            Stmt::Assign(name, expr) => {
                let val = self.eval(expr, host)?;
                self.assign_var(name, val);
                Ok(Flow::Normal(ScriptValue::Null))
            }
            Stmt::IndexAssign(name, idx_e, val_e) => {
                self.exec_index_assign(name, idx_e, val_e, host)
            }
            Stmt::Expr(expr) => Ok(Flow::Normal(self.eval(expr, host)?)),
            Stmt::If(cond, then_b, else_b) => self.exec_if(cond, then_b, else_b, host),
            Stmt::While(cond, body) => self.exec_while(cond, body, host),
            Stmt::ForRange(var, start_e, end_e, body) => {
                self.exec_for_range(var, start_e, end_e, body, host)
            }
            Stmt::FnDef(name, params, body) => {
                self.register_fn_def(name, params, body);
                Ok(Flow::Normal(ScriptValue::Null))
            }
            Stmt::Return(opt) => self.exec_return(opt.as_ref(), host),
            Stmt::Break => Ok(Flow::Break),
            Stmt::Continue => Ok(Flow::Continue),
        }
    }

    fn exec_if(
        &mut self,
        cond: &Expr,
        then_b: &[Stmt],
        else_b: &[Stmt],
        host: &mut dyn ScriptHost,
    ) -> Result<Flow, ScriptError> {
        if self.eval(cond, host)?.is_truthy() {
            self.exec_block(then_b, true, host)
        } else if !else_b.is_empty() {
            self.exec_block(else_b, true, host)
        } else {
            Ok(Flow::Normal(ScriptValue::Null))
        }
    }

    fn register_fn_def(&mut self, name: &str, params: &[String], body: &[Stmt]) {
        if let Some(slot) = self.funcs.iter_mut().find(|func| func.name == name) {
            slot.params.clear();
            slot.params.extend_from_slice(params);
            slot.body.clear();
            slot.body.extend_from_slice(body);
        } else {
            self.funcs.push(ScriptFuncDef {
                name: name.to_string(),
                params: params.to_vec(),
                body: body.to_vec(),
            });
        }
    }

    fn exec_return(
        &mut self,
        opt: Option<&Expr>,
        host: &mut dyn ScriptHost,
    ) -> Result<Flow, ScriptError> {
        let val = match opt {
            Some(expr) => self.eval(expr, host)?,
            None => ScriptValue::Null,
        };
        Ok(Flow::Return(val))
    }

    fn exec_index_assign(
        &mut self,
        name: &str,
        idx_e: &Expr,
        val_e: &Expr,
        host: &mut dyn ScriptHost,
    ) -> Result<Flow, ScriptError> {
        let idx = self.eval(idx_e, host)?.as_i64()?;
        let val = self.eval(val_e, host)?;
        let Ok(index) = usize::try_from(idx) else {
            return Err(ScriptError::Runtime(format!("index {idx} out of bounds")));
        };
        for scope in self.scopes.iter_mut().rev() {
            if let Some((_, ScriptValue::List(items))) = scope.iter_mut().find(|(n, _)| n == name) {
                let Some(slot) = items.get_mut(index) else {
                    return Err(ScriptError::Runtime(format!("index {idx} out of bounds")));
                };
                *slot = val;
                return Ok(Flow::Normal(ScriptValue::Null));
            }
        }
        Err(ScriptError::Runtime(format!("'{name}' is not a list")))
    }

    fn exec_while(
        &mut self,
        cond: &Expr,
        body: &[Stmt],
        host: &mut dyn ScriptHost,
    ) -> Result<Flow, ScriptError> {
        while self.eval(cond, host)?.is_truthy() {
            self.budget.tick()?;
            match self.exec_block(body, true, host)? {
                Flow::Break => break,
                Flow::Return(v) => return Ok(Flow::Return(v)),
                Flow::Continue | Flow::Normal(_) => {}
            }
        }
        Ok(Flow::Normal(ScriptValue::Null))
    }

    fn exec_for_range(
        &mut self,
        var: &str,
        start_e: &Expr,
        end_e: &Expr,
        body: &[Stmt],
        host: &mut dyn ScriptHost,
    ) -> Result<Flow, ScriptError> {
        let start = self.eval(start_e, host)?.as_i64()?;
        let end = self.eval(end_e, host)?.as_i64()?;
        let mut cur = start;
        while cur < end {
            self.budget.tick()?;
            self.scopes
                .push(vec![(var.to_string(), ScriptValue::Int(cur))]);
            let res = self.exec_block(body, false, host);
            self.scopes.pop();
            match res? {
                Flow::Break => break,
                Flow::Return(v) => return Ok(Flow::Return(v)),
                Flow::Continue | Flow::Normal(_) => {}
            }
            cur = cur.saturating_add(1);
        }
        Ok(Flow::Normal(ScriptValue::Null))
    }

    fn eval(&mut self, expr: &Expr, host: &mut dyn ScriptHost) -> Result<ScriptValue, ScriptError> {
        self.budget.tick()?;
        match expr {
            Expr::Int(v) => Ok(ScriptValue::Int(*v)),
            Expr::Float(v) => Ok(ScriptValue::Float(*v)),
            Expr::Str(s) => Ok(ScriptValue::Str(s.clone())),
            Expr::Bool(b) => Ok(ScriptValue::Bool(*b)),
            Expr::Null => Ok(ScriptValue::Null),
            Expr::Var(name) => self.eval_var(name, host),
            Expr::List(items) => self.eval_list(items, host),
            Expr::Index(base_e, idx_e) => self.eval_index(base_e, idx_e, host),
            Expr::Unary(op, inner) => {
                let value = self.eval(inner, host)?;
                eval_unary(*op, &value)
            }
            Expr::Binary(op, lhs_e, rhs_e) => self.eval_binary_expr(*op, lhs_e, rhs_e, host),
            Expr::Call(name, arg_exprs) => self.eval_call_expr(name, arg_exprs, host),
            Expr::MethodCall(recv_e, name, arg_exprs) => {
                self.eval_method_expr(recv_e, name, arg_exprs, host)
            }
            Expr::Field(recv_e, name) => {
                let recv = self.eval(recv_e, host)?;
                host.field(recv, name)
            }
            Expr::Closure(params, body) => Ok(ScriptValue::Closure(ScriptClosure {
                params: params.clone(),
                body: Rc::clone(body),
                captured: self.capture_env(),
                funcs: Rc::new(self.funcs.clone()),
            })),
            Expr::If(cond, then_b, else_b) => {
                Ok(self.exec_if(cond, then_b, else_b, host)?.into_value())
            }
        }
    }

    fn eval_var(&self, name: &str, host: &mut dyn ScriptHost) -> Result<ScriptValue, ScriptError> {
        self.lookup_var(name)
            .or_else(|| host.resolve_global(name))
            .ok_or_else(|| ScriptError::Runtime(format!("undefined variable '{name}'")))
    }

    fn eval_list(
        &mut self,
        items: &[Expr],
        host: &mut dyn ScriptHost,
    ) -> Result<ScriptValue, ScriptError> {
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            out.push(self.eval(item, host)?);
        }
        Ok(ScriptValue::List(out))
    }

    fn eval_call_expr(
        &mut self,
        name: &str,
        arg_exprs: &[Expr],
        host: &mut dyn ScriptHost,
    ) -> Result<ScriptValue, ScriptError> {
        let mut args = Vec::with_capacity(arg_exprs.len());
        for arg in arg_exprs {
            args.push(self.eval(arg, host)?);
        }
        self.eval_call(name, &args, host)
    }

    fn eval_method_expr(
        &mut self,
        recv_e: &Expr,
        name: &str,
        arg_exprs: &[Expr],
        host: &mut dyn ScriptHost,
    ) -> Result<ScriptValue, ScriptError> {
        let recv = self.eval(recv_e, host)?;
        let mut args = Vec::with_capacity(arg_exprs.len());
        for arg in arg_exprs {
            args.push(self.eval(arg, host)?);
        }
        eval_method(recv, name, args, host)
    }

    fn eval_index(
        &mut self,
        base_e: &Expr,
        idx_e: &Expr,
        host: &mut dyn ScriptHost,
    ) -> Result<ScriptValue, ScriptError> {
        let base = self.eval(base_e, host)?;
        let idx = self.eval(idx_e, host)?.as_i64()?;
        let Ok(index) = usize::try_from(idx) else {
            return Err(ScriptError::Runtime(format!("index {idx} out of bounds")));
        };
        match base {
            ScriptValue::List(items) => items
                .get(index)
                .cloned()
                .ok_or_else(|| ScriptError::Runtime(format!("list index {idx} out of bounds"))),
            ScriptValue::Str(text) => text
                .as_bytes()
                .get(index)
                .map(|&b| ScriptValue::Int(i64::from(b)))
                .ok_or_else(|| ScriptError::Runtime(format!("string index {idx} out of bounds"))),
            _ => Err(ScriptError::Runtime(
                "cannot index non-list/string".to_string(),
            )),
        }
    }

    fn eval_binary_expr(
        &mut self,
        op: BinOp,
        lhs_e: &Expr,
        rhs_e: &Expr,
        host: &mut dyn ScriptHost,
    ) -> Result<ScriptValue, ScriptError> {
        if matches!(op, BinOp::And) {
            let lhs = self.eval(lhs_e, host)?;
            return Ok(ScriptValue::Bool(
                lhs.is_truthy() && self.eval(rhs_e, host)?.is_truthy(),
            ));
        }
        if matches!(op, BinOp::Or) {
            let lhs = self.eval(lhs_e, host)?;
            return Ok(ScriptValue::Bool(
                lhs.is_truthy() || self.eval(rhs_e, host)?.is_truthy(),
            ));
        }
        let lhs = self.eval(lhs_e, host)?;
        let rhs = self.eval(rhs_e, host)?;
        eval_binary(op, lhs, rhs)
    }

    fn eval_call(
        &mut self,
        name: &str,
        args: &[ScriptValue],
        host: &mut dyn ScriptHost,
    ) -> Result<ScriptValue, ScriptError> {
        if let Some(res) = host.call(name, args.to_vec(), &self.budget) {
            return res;
        }
        if let Some(ScriptValue::Closure(closure)) = self.lookup_var(name) {
            return invoke_closure(&closure, args, &self.budget, host);
        }
        if let Some(func) = self.funcs.iter().find(|f| f.name == name).cloned() {
            if self.depth >= MAX_CALL_DEPTH {
                return Err(ScriptError::RecursionDepthExceeded {
                    limit: MAX_CALL_DEPTH,
                });
            }
            self.depth += 1;
            let mut frame = Vec::with_capacity(func.params.len());
            for (index, param) in func.params.iter().enumerate() {
                frame.push((
                    param.clone(),
                    args.get(index).cloned().unwrap_or(ScriptValue::Null),
                ));
            }
            self.scopes.push(frame);
            let res = self.exec_block(&func.body, false, host);
            self.scopes.pop();
            self.depth -= 1;
            return Ok(res?.into_value());
        }
        eval_pure_builtin(name, args)
    }
}

fn eval_unary(op: UnOp, value: &ScriptValue) -> Result<ScriptValue, ScriptError> {
    match op {
        UnOp::Neg => match value {
            ScriptValue::Int(v) => Ok(ScriptValue::Int(v.wrapping_neg())),
            ScriptValue::Float(v) => Ok(ScriptValue::Float(-v)),
            _ => Err(ScriptError::Runtime("cannot negate non-number".to_string())),
        },
        UnOp::Not => Ok(ScriptValue::Bool(!value.is_truthy())),
    }
}

fn eval_method(
    recv: ScriptValue,
    name: &str,
    args: Vec<ScriptValue>,
    host: &mut dyn ScriptHost,
) -> Result<ScriptValue, ScriptError> {
    match (&recv, name) {
        (ScriptValue::List(items), "len") => {
            let len = i64::try_from(items.len()).unwrap_or(i64::MAX);
            Ok(ScriptValue::Int(len))
        }
        (ScriptValue::Str(text), "len") => {
            let len = i64::try_from(text.len()).unwrap_or(i64::MAX);
            Ok(ScriptValue::Int(len))
        }
        _ => host.method(recv, name, args),
    }
}

fn eval_binary(op: BinOp, lhs: ScriptValue, rhs: ScriptValue) -> Result<ScriptValue, ScriptError> {
    if matches!(
        op,
        BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr
    ) {
        return eval_bitwise_binary(op, lhs.as_i64()?, rhs.as_i64()?);
    }
    match (op, lhs, rhs) {
        (BinOp::Add, ScriptValue::List(mut a), ScriptValue::List(b)) => {
            a.extend(b);
            Ok(ScriptValue::List(a))
        }
        (BinOp::Add, ScriptValue::Str(a), b) => {
            Ok(ScriptValue::Str(format!("{a}{}", b.to_display())))
        }
        (BinOp::Add, a, ScriptValue::Str(b)) => {
            Ok(ScriptValue::Str(format!("{}{b}", a.to_display())))
        }
        (op, ScriptValue::Int(a), ScriptValue::Int(b)) => eval_int_binary(op, a, b),
        (BinOp::Eq, ScriptValue::Str(a), ScriptValue::Str(b)) => Ok(ScriptValue::Bool(a == b)),
        (BinOp::Ne, ScriptValue::Str(a), ScriptValue::Str(b)) => Ok(ScriptValue::Bool(a != b)),
        (BinOp::Eq, ScriptValue::Bool(a), ScriptValue::Bool(b)) => Ok(ScriptValue::Bool(a == b)),
        (BinOp::Ne, ScriptValue::Bool(a), ScriptValue::Bool(b)) => Ok(ScriptValue::Bool(a != b)),
        (op, a, b) => eval_float_binary(op, a.as_f64()?, b.as_f64()?),
    }
}

fn eval_bitwise_binary(op: BinOp, a: i64, b: i64) -> Result<ScriptValue, ScriptError> {
    let shift = u32::try_from(b.clamp(0, 63)).unwrap_or(0);
    let value = match op {
        BinOp::BitAnd => a & b,
        BinOp::BitOr => a | b,
        BinOp::BitXor => a ^ b,
        BinOp::Shl => a.wrapping_shl(shift),
        BinOp::Shr => {
            let bits = u64::from_ne_bytes(a.to_ne_bytes()).wrapping_shr(shift);
            i64::from_ne_bytes(bits.to_ne_bytes())
        }
        _ => return Err(ScriptError::Runtime("unsupported bitwise op".to_string())),
    };
    Ok(ScriptValue::Int(value))
}

fn eval_int_binary(op: BinOp, a: i64, b: i64) -> Result<ScriptValue, ScriptError> {
    match op {
        BinOp::Add => Ok(ScriptValue::Int(a.wrapping_add(b))),
        BinOp::Sub => Ok(ScriptValue::Int(a.wrapping_sub(b))),
        BinOp::Mul => Ok(ScriptValue::Int(a.wrapping_mul(b))),
        BinOp::Div if b == 0 => Err(ScriptError::Runtime("division by zero".to_string())),
        BinOp::Div => Ok(ScriptValue::Int(a.wrapping_div(b))),
        BinOp::Mod if b == 0 => Err(ScriptError::Runtime("modulo by zero".to_string())),
        BinOp::Mod => Ok(ScriptValue::Int(a.wrapping_rem(b))),
        BinOp::Eq => Ok(ScriptValue::Bool(a == b)),
        BinOp::Ne => Ok(ScriptValue::Bool(a != b)),
        BinOp::Lt => Ok(ScriptValue::Bool(a < b)),
        BinOp::Le => Ok(ScriptValue::Bool(a <= b)),
        BinOp::Gt => Ok(ScriptValue::Bool(a > b)),
        BinOp::Ge => Ok(ScriptValue::Bool(a >= b)),
        _ => Err(ScriptError::Runtime("unsupported binary op".to_string())),
    }
}

fn eval_float_binary(op: BinOp, a: f64, b: f64) -> Result<ScriptValue, ScriptError> {
    match op {
        BinOp::Add => Ok(ScriptValue::Float(a + b)),
        BinOp::Sub => Ok(ScriptValue::Float(a - b)),
        BinOp::Mul => Ok(ScriptValue::Float(a * b)),
        BinOp::Div => {
            if b == 0.0 {
                Err(ScriptError::Runtime("division by zero".to_string()))
            } else {
                Ok(ScriptValue::Float(a / b))
            }
        }
        BinOp::Mod => Ok(ScriptValue::Float(a % b)),
        BinOp::Eq => Ok(ScriptValue::Bool((a - b).abs() < 1e-12)),
        BinOp::Ne => Ok(ScriptValue::Bool((a - b).abs() >= 1e-12)),
        BinOp::Lt => Ok(ScriptValue::Bool(a < b)),
        BinOp::Le => Ok(ScriptValue::Bool(a <= b)),
        BinOp::Gt => Ok(ScriptValue::Bool(a > b)),
        BinOp::Ge => Ok(ScriptValue::Bool(a >= b)),
        _ => Err(ScriptError::Runtime("unsupported binary op".to_string())),
    }
}

fn arg_f64(args: &[ScriptValue], index: usize, name: &str) -> Result<f64, ScriptError> {
    args.get(index)
        .ok_or_else(|| ScriptError::Runtime(format!("{name}: missing numeric arg {index}")))?
        .as_f64()
}

fn eval_pure_builtin(name: &str, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
    if let Some(res) = eval_unary_math_builtin(name, args)? {
        return Ok(res);
    }
    if let Some(res) = eval_range_math_builtin(name, args)? {
        return Ok(res);
    }
    eval_conversion_builtin(name, args)
}

fn eval_unary_math_builtin(
    name: &str,
    args: &[ScriptValue],
) -> Result<Option<ScriptValue>, ScriptError> {
    let f: fn(f64) -> f64 = match name {
        "abs" => f64::abs,
        "sqrt" => f64::sqrt,
        "sin" => f64::sin,
        "cos" => f64::cos,
        "tan" => f64::tan,
        "floor" => f64::floor,
        "ceil" => f64::ceil,
        "round" => f64::round,
        _ => return Ok(None),
    };
    Ok(Some(ScriptValue::Float(f(arg_f64(args, 0, name)?))))
}

fn eval_range_math_builtin(
    name: &str,
    args: &[ScriptValue],
) -> Result<Option<ScriptValue>, ScriptError> {
    let val = match name {
        "min" => arg_f64(args, 0, name)?.min(arg_f64(args, 1, name)?),
        "max" => arg_f64(args, 0, name)?.max(arg_f64(args, 1, name)?),
        "clamp" => arg_f64(args, 0, name)?.clamp(arg_f64(args, 1, name)?, arg_f64(args, 2, name)?),
        "lerp" => {
            let a = arg_f64(args, 0, name)?;
            let b = arg_f64(args, 1, name)?;
            a + (b - a) * arg_f64(args, 2, name)?
        }
        _ => return Ok(None),
    };
    Ok(Some(ScriptValue::Float(val)))
}

fn eval_conversion_builtin(name: &str, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
    match name {
        "int" => Ok(ScriptValue::Int(
            args.first()
                .ok_or_else(|| ScriptError::Runtime("int(x)".to_string()))?
                .as_i64()?,
        )),
        "float" => Ok(ScriptValue::Float(arg_f64(args, 0, name)?)),
        "str" => Ok(ScriptValue::Str(
            args.first().map_or_default(ScriptValue::to_display),
        )),
        "len" => match args.first() {
            Some(ScriptValue::List(items)) => Ok(ScriptValue::Int(
                i64::try_from(items.len()).unwrap_or(i64::MAX),
            )),
            Some(ScriptValue::Str(text)) => Ok(ScriptValue::Int(
                i64::try_from(text.len()).unwrap_or(i64::MAX),
            )),
            _ => Err(ScriptError::Runtime("len(list_or_string)".to_string())),
        },
        _ => Err(ScriptError::Runtime(format!("unknown function '{name}'"))),
    }
}
