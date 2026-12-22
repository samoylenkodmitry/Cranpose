//! What a shaded surface's shader does to the alpha of the surface.

// Whether `fn shade(surface: ShadedSurface) -> vec4<f32>` guarantees output
// alpha >= 1 whenever `surface.color.a == 1` and never discards.
pub(crate) fn shade_preserves_alpha(module: &naga::Module) -> bool {
    let mut discards = false;
    for (_, f) in module.functions.iter() {
        visit_block(&f.body, &mut |stmt| {
            if matches!(stmt, naga::Statement::Kill) {
                discards = true;
            }
        });
    }
    if discards {
        return false;
    }
    let Some((_, func)) = module
        .functions
        .iter()
        .find(|(_, f)| f.name.as_deref() == Some("shade"))
    else {
        return false;
    };
    let mut returns = 0usize;
    let mut ok = true;
    visit_block(&func.body, &mut |stmt| {
        if let naga::Statement::Return { value } = stmt {
            returns += 1;
            let Some(expr) = value else {
                ok = false;
                return;
            };
            if !vec4_preserves_alpha(module, func, *expr, 8) {
                ok = false;
            }
        }
    });
    ok && returns > 0
}

fn visit_block(block: &naga::Block, f: &mut impl FnMut(&naga::Statement)) {
    for stmt in block {
        f(stmt);
        match stmt {
            naga::Statement::Block(inner) => visit_block(inner, f),
            naga::Statement::If { accept, reject, .. } => {
                visit_block(accept, f);
                visit_block(reject, f);
            }
            naga::Statement::Switch { cases, .. } => {
                for case in cases {
                    visit_block(&case.body, f);
                }
            }
            naga::Statement::Loop {
                body, continuing, ..
            } => {
                visit_block(body, f);
                visit_block(continuing, f);
            }
            _ => {}
        }
    }
}

fn is_surface_color(func: &naga::Function, expr: naga::Handle<naga::Expression>) -> bool {
    matches!(
        func.expressions[expr],
        naga::Expression::AccessIndex { base, index: 0 }
            if matches!(func.expressions[base], naga::Expression::FunctionArgument(0))
    )
}

fn is_const_at_least_one(module: &naga::Module, expr: &naga::Expression) -> bool {
    match expr {
        naga::Expression::Literal(naga::Literal::F32(v)) => *v >= 1.0,
        naga::Expression::Literal(naga::Literal::AbstractFloat(v)) => *v >= 1.0,
        naga::Expression::Constant(handle) => is_const_at_least_one(
            module,
            &module.global_expressions[module.constants[*handle].init],
        ),
        _ => false,
    }
}

fn scalar_preserves_alpha(
    module: &naga::Module,
    func: &naga::Function,
    expr: naga::Handle<naga::Expression>,
    depth: u8,
) -> bool {
    if depth == 0 {
        return false;
    }
    match &func.expressions[expr] {
        e if is_const_at_least_one(module, e) => true,
        naga::Expression::AccessIndex { base, index: 3 } => is_surface_color(func, *base),
        naga::Expression::Select { accept, reject, .. } => {
            scalar_preserves_alpha(module, func, *accept, depth - 1)
                && scalar_preserves_alpha(module, func, *reject, depth - 1)
        }
        naga::Expression::Load { pointer } => {
            let naga::Expression::LocalVariable(local) = func.expressions[*pointer] else {
                return false;
            };
            local_preserves(module, func, local, depth - 1, scalar_preserves_alpha)
        }
        _ => false,
    }
}

fn vec4_preserves_alpha(
    module: &naga::Module,
    func: &naga::Function,
    expr: naga::Handle<naga::Expression>,
    depth: u8,
) -> bool {
    if depth == 0 {
        return false;
    }
    if is_surface_color(func, expr) {
        return true;
    }
    match &func.expressions[expr] {
        naga::Expression::Compose { components, .. } => components
            .last()
            .is_some_and(|&alpha| scalar_preserves_alpha(module, func, alpha, depth - 1)),
        naga::Expression::Binary {
            op: naga::BinaryOperator::Multiply,
            left,
            right,
        } => {
            (vec4_preserves_alpha(module, func, *left, depth - 1)
                && scalar_preserves_alpha(module, func, *right, depth - 1))
                || (scalar_preserves_alpha(module, func, *left, depth - 1)
                    && vec4_preserves_alpha(module, func, *right, depth - 1))
                || (vec4_preserves_alpha(module, func, *left, depth - 1)
                    && vec4_preserves_alpha(module, func, *right, depth - 1))
        }
        naga::Expression::Select { accept, reject, .. } => {
            vec4_preserves_alpha(module, func, *accept, depth - 1)
                && vec4_preserves_alpha(module, func, *reject, depth - 1)
        }
        naga::Expression::Load { pointer } => {
            let naga::Expression::LocalVariable(local) = func.expressions[*pointer] else {
                return false;
            };
            local_preserves(module, func, local, depth - 1, vec4_preserves_alpha)
        }
        _ => false,
    }
}

fn local_preserves(
    module: &naga::Module,
    func: &naga::Function,
    local: naga::Handle<naga::LocalVariable>,
    depth: u8,
    check: fn(&naga::Module, &naga::Function, naga::Handle<naga::Expression>, u8) -> bool,
) -> bool {
    let Some(init) = func.local_variables[local].init else {
        return false;
    };
    if !check(module, func, init, depth) {
        return false;
    }
    let mut ok = true;
    visit_block(&func.body, &mut |stmt| match stmt {
        naga::Statement::Store { pointer, value } => {
            if matches!(func.expressions[*pointer], naga::Expression::LocalVariable(v) if v == local)
            {
                if !check(module, func, *value, depth) {
                    ok = false;
                }
            } else if accesses_local(func, *pointer, local) {
                ok = false;
            }
        }
        naga::Statement::Call { arguments, .. }
            if arguments
                .iter()
                .any(|&arg| accesses_local(func, arg, local)) =>
        {
            ok = false;
        }
        _ => {}
    });
    ok
}

fn accesses_local(
    func: &naga::Function,
    mut expr: naga::Handle<naga::Expression>,
    local: naga::Handle<naga::LocalVariable>,
) -> bool {
    for _ in 0..8 {
        match func.expressions[expr] {
            naga::Expression::LocalVariable(v) => return v == local,
            naga::Expression::Access { base, .. } | naga::Expression::AccessIndex { base, .. } => {
                expr = base;
            }
            _ => return false,
        }
    }
    true
}
