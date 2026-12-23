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
        if let Some(rewritten) = match_short_circuit(lines, i) {
            out.push(rewritten);
            i += SHORT_CIRCUIT_LINES;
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

// `if (a) {`, `local = b;`, `} else {`, `local = false;` and `}`.
const SHORT_CIRCUIT_LINES: usize = 5;

struct ShortCircuitBranches<'a> {
    local: &'a str,
    rhs: &'a str,
    fallback: &'a str,
}

fn leading_indent(line: &str) -> &str {
    let trimmed = line.trim_start();
    line.get(..line.len() - trimmed.len()).unwrap_or("")
}

fn match_short_circuit(lines: &[String], start: usize) -> Option<String> {
    let header = lines.get(start)?;
    let indent = leading_indent(header);
    let cond = header.trim().strip_prefix("if (")?.strip_suffix(") {")?;
    if !is_simple_expr(cond) {
        return None;
    }
    let branches = parse_short_circuit_branches(lines, start)?;
    let expr = format_short_circuit(cond, branches.rhs, branches.fallback)?;
    Some(format!("{indent}{} = ({expr});", branches.local))
}

fn parse_short_circuit_branches(
    lines: &[String],
    start: usize,
) -> Option<ShortCircuitBranches<'_>> {
    let (local, rhs) = parse_local_assign(lines.get(start + 1)?.trim())?;
    let has_else = lines.get(start + 2)?.trim() == "} else {";
    let has_end = lines.get(start + 4)?.trim() == "}";
    if !has_else || !has_end || !is_simple_expr(rhs) {
        return None;
    }
    let (else_local, fallback) = parse_local_assign(lines.get(start + 3)?.trim())?;
    (else_local == local).then_some(ShortCircuitBranches {
        local,
        rhs,
        fallback,
    })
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
        if let Some((local, combined)) = try_combine_local_read(lines, i) {
            drop_locals.push(local);
            out.extend(combined);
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

// The operator a local holds goes to the next line where it is all of an operand
// there. In a larger expression a driver compiles it to other code, so the local
// stays, declared where it gets the operator.
fn try_combine_local_read(lines: &[String], index: usize) -> Option<(String, Vec<String>)> {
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
    // The read may stand behind the end of a block that holds the store.
    if next.starts_with(&format!("{local} = ")) || ident_offsets(second, local).is_empty() {
        return None;
    }
    let combined = if is_whole_operand(second, local) {
        vec![replace_single_ident(second, local, expr)?]
    } else {
        let indent = leading_indent(second);
        vec![format!("{indent}bool {local} = {expr};"), second.clone()]
    };
    Some((local.to_string(), combined))
}

fn is_whole_operand(line: &str, ident: &str) -> bool {
    line.split_once(ident).is_some_and(|(before, after)| {
        ["= ", "return ", "if (", "if (!("]
            .iter()
            .any(|head| before.ends_with(head))
            && matches!(after, ";" | ") {" | ")) {")
    })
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
    let prefix = text.get(..pos)?;
    let suffix = text.get(pos + ident.len()..)?;
    let wrapped = replacement.bytes().all(|b| is_ident_byte(b) || b == b'.');
    if wrapped {
        Some(format!("{prefix}{replacement}{suffix}"))
    } else {
        Some(format!("{prefix}({replacement}){suffix}"))
    }
}

fn parse_local_assign(trimmed: &str) -> Option<(&str, &str)> {
    let (name, rhs) = trimmed.split_once(" = ")?;
    let rhs = rhs.strip_suffix(';')?;
    is_local_ident(name).then_some((name, rhs))
}

fn is_local_ident(s: &str) -> bool {
    s == "local"
        || s.strip_prefix("local_")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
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

pub(crate) fn ident_offsets(line: &str, ident: &str) -> Vec<usize> {
    let bytes = line.as_bytes();
    let mut offsets = Vec::new();
    let mut start = 0;
    while let Some(rel) = line.get(start..).and_then(|tail| tail.find(ident)) {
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
