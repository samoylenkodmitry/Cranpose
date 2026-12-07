use naga::{Expression, Handle, Statement};

/// A `match` on `$expression` that hands `$visit` each operand, bound by
/// `$binding` (`ref` or `ref mut`): one list of every expression's operands
/// for reading them and for replacing them.
macro_rules! operands {
    ($expression:expr, $visit:ident, $($binding:tt)+) => {
        match *$expression {
            Expression::Compose { $($binding)+ components, .. } => {
                components.into_iter().for_each(&mut $visit);
            }
            Expression::Access { $($binding)+ base, $($binding)+ index } => {
                $visit(base);
                $visit(index);
            }
            Expression::AccessIndex { $($binding)+ base, .. } => $visit(base),
            Expression::Splat { $($binding)+ value, .. } => $visit(value),
            Expression::Swizzle { $($binding)+ vector, .. } => $visit(vector),
            Expression::Load { $($binding)+ pointer } => $visit(pointer),
            Expression::ImageSample {
                $($binding)+ image,
                $($binding)+ sampler,
                $($binding)+ coordinate,
                $($binding)+ array_index,
                $($binding)+ offset,
                $($binding)+ level,
                $($binding)+ depth_ref,
                ..
            } => {
                $visit(image);
                $visit(sampler);
                $visit(coordinate);
                array_index.into_iter().for_each(&mut $visit);
                offset.into_iter().for_each(&mut $visit);
                match level {
                    naga::SampleLevel::Exact(value) | naga::SampleLevel::Bias(value) => $visit(value),
                    naga::SampleLevel::Gradient { x, y } => {
                        $visit(x);
                        $visit(y);
                    }
                    naga::SampleLevel::Auto | naga::SampleLevel::Zero => {}
                }
                depth_ref.into_iter().for_each(&mut $visit);
            }
            Expression::ImageLoad {
                $($binding)+ image,
                $($binding)+ coordinate,
                $($binding)+ array_index,
                $($binding)+ sample,
                $($binding)+ level,
            } => {
                $visit(image);
                $visit(coordinate);
                array_index.into_iter().for_each(&mut $visit);
                sample.into_iter().for_each(&mut $visit);
                level.into_iter().for_each(&mut $visit);
            }
            Expression::ImageQuery { $($binding)+ image, $($binding)+ query } => {
                $visit(image);
                if let naga::ImageQuery::Size { level: Some(level) } = query {
                    $visit(level);
                }
            }
            Expression::Unary { $($binding)+ expr, .. }
            | Expression::Derivative { $($binding)+ expr, .. }
            | Expression::As { $($binding)+ expr, .. }
            | Expression::Bitcast { $($binding)+ expr, .. }
            | Expression::ArrayLength($($binding)+ expr) => $visit(expr),
            Expression::Binary { $($binding)+ left, $($binding)+ right, .. } => {
                $visit(left);
                $visit(right);
            }
            Expression::Select { $($binding)+ condition, $($binding)+ accept, $($binding)+ reject } => {
                $visit(condition);
                $visit(accept);
                $visit(reject);
            }
            Expression::Relational { $($binding)+ argument, .. } => $visit(argument),
            Expression::Math { $($binding)+ arg, $($binding)+ arg1, $($binding)+ arg2, $($binding)+ arg3, .. } => {
                $visit(arg);
                arg1.into_iter().for_each(&mut $visit);
                arg2.into_iter().for_each(&mut $visit);
                arg3.into_iter().for_each(&mut $visit);
            }
            Expression::RayQueryVertexPositions { $($binding)+ query, .. }
            | Expression::RayQueryGetIntersection { $($binding)+ query, .. } => $visit(query),
            Expression::HitObjectQuery { $($binding)+ hit_object, .. } => $visit(hit_object),
            Expression::CooperativeMultiplyAdd { $($binding)+ a, $($binding)+ b, $($binding)+ c } => {
                $visit(a);
                $visit(b);
                $visit(c);
            }
            Expression::Literal(_)
            | Expression::Constant(_)
            | Expression::Override(_)
            | Expression::ZeroValue(_)
            | Expression::FunctionArgument(_)
            | Expression::GlobalVariable(_)
            | Expression::LocalVariable(_)
            | Expression::CallResult(_)
            | Expression::AtomicResult { .. }
            | Expression::WorkGroupUniformLoadResult { .. }
            | Expression::RayQueryProceedResult
            | Expression::SubgroupBallotResult
            | Expression::SubgroupOperationResult { .. }
            | Expression::CooperativeLoad { .. } => {}
        }
    };
}

/// Calls `visit` with each operand of `expression`.
pub(crate) fn for_each_operand(
    expression: &Expression,
    visit: &mut impl FnMut(Handle<Expression>),
) {
    let mut one = |handle: &Handle<Expression>| visit(*handle);
    operands!(expression, one, ref);
}

/// The expressions a statement reads, but not those of its nested blocks.
pub(crate) fn for_each_statement_operand(
    statement: &Statement,
    visit: &mut impl FnMut(Handle<Expression>),
) {
    match *statement {
        Statement::If { condition, .. } => visit(condition),
        Statement::Switch { selector, .. } => visit(selector),
        Statement::Loop { break_if, .. } => break_if.into_iter().for_each(visit),
        Statement::Return { value } => value.into_iter().for_each(visit),
        Statement::Store { pointer, value } => {
            visit(pointer);
            visit(value);
        }
        Statement::ImageStore {
            image,
            coordinate,
            array_index,
            value,
        } => {
            visit(image);
            visit(coordinate);
            array_index.into_iter().for_each(&mut *visit);
            visit(value);
        }
        Statement::Call { ref arguments, .. } => arguments.iter().copied().for_each(visit),
        _ => {}
    }
}

/// Replaces each operand of `expression` by `map` of it.
pub(crate) fn map_operands(
    expression: &mut Expression,
    map: &mut impl FnMut(Handle<Expression>) -> Handle<Expression>,
) {
    let mut one = |handle: &mut Handle<Expression>| *handle = map(*handle);
    operands!(expression, one, ref mut);
}
