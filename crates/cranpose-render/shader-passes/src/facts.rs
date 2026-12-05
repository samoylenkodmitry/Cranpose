//! Static analysis facts shared between runtime shader validation and
//! build-time shader precompilation.

fn is_position(binding: &Option<naga::Binding>) -> bool {
    matches!(
        binding,
        Some(naga::Binding::BuiltIn(naga::BuiltIn::Position { .. }))
    )
}

/// Returns whether the fragment entry point at `fragment` ignores the
/// `@builtin(position)` input (directly or via its input struct).
pub fn fragment_position_independent(
    module: &naga::Module,
    info: &naga::valid::ModuleInfo,
    fragment: usize,
) -> bool {
    let function = &module.entry_points[fragment].function;
    let info = info.get_entry_point(fragment);
    function.expressions.iter().all(|(handle, expression)| {
        let naga::Expression::FunctionArgument(index) = expression else {
            return true;
        };
        let argument = &function.arguments[*index as usize];
        if is_position(&argument.binding) {
            return info[handle].ref_count == 0;
        }
        let naga::TypeInner::Struct { members, .. } = &module.types[argument.ty].inner else {
            return true;
        };
        if !members.iter().any(|member| is_position(&member.binding)) {
            return true;
        }
        let safe_uses = function
            .expressions
            .iter()
            .filter(|(_, expression)| {
                matches!(
                    expression,
                    naga::Expression::AccessIndex { base, index }
                        if *base == handle && !is_position(&members[*index as usize].binding)
                )
            })
            .count();
        safe_uses == info[handle].ref_count
    })
}

/// Returns whether any function of `module` queries the dimensions of the
/// input texture at group 0, binding 0 (or any texture argument).
pub fn queries_input_size(module: &naga::Module) -> bool {
    let input = module.global_variables.iter().find_map(|(handle, global)| {
        let binding = global.binding.as_ref()?;
        (binding.group == 0 && binding.binding == 0).then_some(handle)
    });
    let functions = module.functions.iter().map(|(_, function)| function);
    let entry_points = module.entry_points.iter().map(|entry| &entry.function);
    functions.chain(entry_points).any(|function| {
        function.expressions.iter().any(|(_, expression)| {
            let naga::Expression::ImageQuery {
                image,
                query: naga::ImageQuery::Size { .. },
            } = expression
            else {
                return false;
            };
            match function.expressions[*image] {
                naga::Expression::GlobalVariable(global) => Some(global) == input,
                _ => true,
            }
        })
    })
}
