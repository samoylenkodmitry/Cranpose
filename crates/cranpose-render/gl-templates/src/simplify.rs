// Reconstructs GLSL short-circuit `&&` and `||` expressions from Naga's lowered
// `bool local_N = false; if (a) { local_N = b; } else { local_N = false; }`
// blocks, preserving indentation so template piece splitting stays unchanged.

pub(crate) fn run(glsl: &str) -> String {
    let raw: Vec<&str> = glsl.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(raw.len());
    let mut index = 0;
    while index < raw.len() {
        if is_function_start(raw[index]) {
            let end = find_function_end(&raw, index);
            let mut body: Vec<String> = raw[index..end].iter().map(|s| (*s).to_string()).collect();
            simplify_function(&mut body);
            out.extend(body);
            index = end;
        } else {
            out.push(raw[index].to_string());
            index += 1;
        }
    }
    let mut joined = out.join("\n");
    if glsl.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

fn is_function_start(line: &str) -> bool {
    !line.starts_with([' ', '\t', '#'])
        && !line.starts_with("struct ")
        && line.contains('(')
        && line.trim_end().ends_with('{')
}

fn find_function_end(lines: &[&str], start: usize) -> usize {
    let mut depth = 0i32;
    for (offset, line) in lines[start..].iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') {
            continue;
        }
        for byte in trimmed.bytes() {
            if byte == b'{' {
                depth += 1;
            } else if byte == b'}' {
                depth -= 1;
            }
        }
        if depth <= 0 {
            return start + offset + 1;
        }
    }
    lines.len()
}

fn simplify_function(lines: &mut Vec<String>) {
    loop {
        let mut changed = rewrite_short_circuit_blocks(lines);
        changed |= inline_single_use_locals(lines);
        changed |= inline_adjacent_bool_temps(lines);
        if !changed {
            break;
        }
    }
}

fn rewrite_short_circuit_blocks(lines: &mut Vec<String>) -> bool {
    let mut changed = false;
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        if let Some((rewritten, consumed)) = match_short_circuit(lines, i) {
            out.push(rewritten);
            i += consumed;
            changed = true;
        } else {
            out.push(lines[i].clone());
            i += 1;
        }
    }
    if changed {
        *lines = out;
    }
    changed
}

struct ShortCircuitBranches<'a> {
    local: &'a str,
    temp_line: Option<(&'a str, &'a str)>,
    rhs_raw: &'a str,
    fallback: &'a str,
    consumed: usize,
}

fn match_short_circuit(lines: &[String], start: usize) -> Option<(String, usize)> {
    let header = lines.get(start)?;
    let indent_len = header.len() - header.trim_start().len();
    let indent = &header[..indent_len];
    let cond = header.trim().strip_prefix("if (")?.strip_suffix(") {")?;
    if !is_simple_expr(cond) {
        return None;
    }
    let branches = parse_short_circuit_branches(lines, start)?;
    let rhs = resolve_branch_rhs(branches.temp_line, branches.rhs_raw)?;
    let expr = format_short_circuit(cond, &rhs, branches.fallback)?;
    Some((
        format!("{indent}{} = ({expr});", branches.local),
        branches.consumed,
    ))
}

fn parse_short_circuit_branches(
    lines: &[String],
    start: usize,
) -> Option<ShortCircuitBranches<'_>> {
    // Accept either direct assignment or one preceding single-use SSA temp line.
    let (temp_line, assign_idx) = match parse_temp_decl(lines.get(start + 1)?.trim()) {
        Some(pair) if count_ident(lines, pair.0) == 2 => (Some(pair), start + 2),
        _ => (None, start + 1),
    };
    let (local, rhs_raw) = parse_local_assign(lines.get(assign_idx)?.trim())?;
    let has_else = lines.get(assign_idx + 1)?.trim() == "} else {";
    let has_end = lines.get(assign_idx + 3)?.trim() == "}";
    if !has_else || !has_end {
        return None;
    }
    let (else_local, fallback) = parse_local_assign(lines.get(assign_idx + 2)?.trim())?;
    (else_local == local).then_some(ShortCircuitBranches {
        local,
        temp_line,
        rhs_raw,
        fallback,
        consumed: assign_idx + 4 - start,
    })
}

fn resolve_branch_rhs(temp_line: Option<(&str, &str)>, rhs_raw: &str) -> Option<String> {
    let rhs = match temp_line {
        Some((name, init)) => replace_single_ident(rhs_raw, name, init)?,
        None => rhs_raw.to_string(),
    };
    is_simple_expr(&rhs).then_some(rhs)
}

fn format_short_circuit(cond: &str, rhs: &str, fallback: &str) -> Option<String> {
    match fallback {
        "false" => Some(format!("{cond} && {rhs}")),
        "true" => Some(format!("{} || {rhs}", strip_outer_negation(cond)?)),
        _ => None,
    }
}

fn inline_single_use_locals(lines: &mut Vec<String>) -> bool {
    let mut drop_locals: Vec<String> = Vec::new();
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        if let Some(combined) = try_combine_local_read(lines, i) {
            drop_locals.push(combined.0);
            out.push(combined.1);
            i += 2;
        } else {
            out.push(lines[i].clone());
            i += 1;
        }
    }
    if drop_locals.is_empty() {
        return false;
    }
    out.retain(|line| {
        parse_local_decl(line.trim()).is_none_or(|name| !drop_locals.iter().any(|d| d == name))
    });
    *lines = out;
    true
}

fn try_combine_local_read(lines: &[String], index: usize) -> Option<(String, String)> {
    let first = lines.get(index)?;
    let second = lines.get(index + 1)?;
    let next = second.trim_start();
    if next.starts_with(['#']) || next.starts_with("while ") || next.starts_with("for ") {
        return None;
    }
    let (local, expr) = parse_local_assign(first.trim())?;
    if !is_simple_expr(expr) || has_assignment(expr) || count_ident(lines, local) != 3 {
        return None;
    }
    if !lines
        .iter()
        .any(|l| parse_local_decl(l.trim()) == Some(local))
    {
        return None;
    }
    let merged = if let Some(rest) = next.strip_prefix("bool ")
        && let Some((temp, rhs)) = rest.split_once(" = ")
        && rhs.strip_suffix(';') == Some(local)
        && is_ssa_temp(temp)
    {
        format!(
            "{}bool {temp} = {expr};",
            &second[..second.len() - next.len()]
        )
    } else if next.starts_with(&format!("{local} = ")) {
        return None;
    } else {
        replace_single_ident(second, local, expr)?
    };
    Some((local.to_string(), merged))
}

fn inline_adjacent_bool_temps(lines: &mut Vec<String>) -> bool {
    let mut changed = false;
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        if let Some(merged) = try_inline_bool_temp(lines, i) {
            out.push(merged);
            i += 2;
            changed = true;
        } else {
            out.push(lines[i].clone());
            i += 1;
        }
    }
    if changed {
        *lines = out;
    }
    changed
}

fn try_inline_bool_temp(lines: &[String], index: usize) -> Option<String> {
    let first = lines.get(index)?;
    let second = lines.get(index + 1)?;
    let indent_len = second.len() - second.trim_start().len();
    let indent = &second[..indent_len];
    let rest = first.trim().strip_prefix("bool ")?;
    let (temp, expr) = rest.split_once(" = ")?;
    let expr = expr.strip_suffix(';')?;
    if !is_ssa_temp(temp) || count_ident(lines, temp) != 2 {
        return None;
    }
    let next = second.trim();
    if next
        .strip_prefix("if (")
        .and_then(|s| s.strip_suffix(") {"))
        == Some(temp)
    {
        Some(format!("{indent}if ({expr}) {{"))
    } else if next
        .strip_prefix("if (!(")
        .and_then(|s| s.strip_suffix(")) {"))
        == Some(temp)
    {
        Some(format!("{indent}if (!({expr})) {{"))
    } else if next
        .strip_prefix("return ")
        .and_then(|s| s.strip_suffix(';'))
        == Some(temp)
    {
        Some(format!("{indent}return {expr};"))
    } else {
        None
    }
}

fn parse_local_decl(trimmed: &str) -> Option<&str> {
    let name = trimmed.strip_prefix("bool ")?.strip_suffix(" = false;")?;
    is_local_ident(name).then_some(name)
}

fn replace_single_ident(text: &str, ident: &str, replacement: &str) -> Option<String> {
    let offsets = ident_offsets(text, ident);
    if offsets.len() != 1 {
        return None;
    }
    let pos = offsets[0];
    let wrapped = replacement.bytes().all(|b| is_ident_byte(b) || b == b'.');
    if wrapped {
        Some(format!(
            "{}{replacement}{}",
            &text[..pos],
            &text[pos + ident.len()..]
        ))
    } else {
        Some(format!(
            "{}({replacement}){}",
            &text[..pos],
            &text[pos + ident.len()..]
        ))
    }
}

fn parse_local_assign(trimmed: &str) -> Option<(&str, &str)> {
    let (name, rhs) = trimmed.split_once(" = ")?;
    let rhs = rhs.strip_suffix(';')?;
    is_local_ident(name).then_some((name, rhs))
}

fn parse_temp_decl(trimmed: &str) -> Option<(&str, &str)> {
    let (decl, init) = trimmed.split_once(" = ")?;
    let init = init.strip_suffix(';')?;
    let (ty, name) = decl.split_once(' ')?;
    if !is_ident(ty) || !is_ssa_temp(name) || !is_simple_expr(init) || has_assignment(init) {
        return None;
    }
    Some((name, init))
}

fn is_local_ident(s: &str) -> bool {
    s == "local"
        || s.strip_prefix("local_")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

fn is_ssa_temp(s: &str) -> bool {
    s.strip_prefix("_e")
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_ident(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(is_ident_byte)
}

fn strip_outer_negation(cond: &str) -> Option<&str> {
    let inner = cond.strip_prefix("!(")?.strip_suffix(')')?;
    let mut depth = 1i32;
    for byte in inner.bytes() {
        if byte == b'(' {
            depth += 1;
        } else if byte == b')' {
            depth -= 1;
            if depth == 0 {
                return None;
            }
        }
    }
    (depth == 1).then_some(inner)
}

fn is_simple_expr(s: &str) -> bool {
    !s.is_empty() && !s.contains([';', '{', '}', '#'])
}

fn has_assignment(s: &str) -> bool {
    let bytes = s.as_bytes();
    if s.contains("++") || s.contains("--") {
        return true;
    }
    bytes.iter().enumerate().any(|(i, &b)| {
        b == b'='
            && bytes.get(i + 1) != Some(&b'=')
            && (i == 0 || !matches!(bytes[i - 1], b'=' | b'!' | b'<' | b'>'))
    })
}

fn count_ident(lines: &[String], ident: &str) -> usize {
    lines
        .iter()
        .map(|line| ident_offsets(line, ident).len())
        .sum()
}

fn ident_offsets(line: &str, ident: &str) -> Vec<usize> {
    let bytes = line.as_bytes();
    let mut offsets = Vec::new();
    let mut start = 0;
    while let Some(rel) = line[start..].find(ident) {
        let pos = start + rel;
        let end = pos + ident.len();
        let left_ok = pos == 0 || !is_ident_byte(bytes[pos - 1]);
        let right_ok = end == bytes.len() || !is_ident_byte(bytes[end]);
        if left_ok && right_ok {
            offsets.push(pos);
        }
        start = end;
    }
    offsets
}
