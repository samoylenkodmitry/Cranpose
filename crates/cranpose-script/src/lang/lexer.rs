use crate::error::ScriptError;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Tok {
    Int(i64),
    Float(f64),
    Str(String),
    Ident(String),
    KwLet,
    KwFn,
    KwIf,
    KwElse,
    KwWhile,
    KwFor,
    KwIn,
    KwReturn,
    KwBreak,
    KwContinue,
    KwTrue,
    KwFalse,
    KwNull,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Semi,
    Dot,
    DotDot,
    Plus,
    Minus,
    Star,
    Slash,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    Percent,
    Amp,
    Pipe,
    Caret,
    Shl,
    Shr,
    AndAnd,
    OrOr,
    Bang,
    Eq,
    EqEq,
    BangEq,
    Lt,
    Le,
    Gt,
    Ge,
    Eof,
}

pub(crate) fn lex(src: &str) -> Result<Vec<Tok>, ScriptError> {
    let bytes = src.as_bytes();
    let mut i = 0_usize;
    let mut out = Vec::new();
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if (c == b'/' && bytes.get(i + 1) == Some(&b'/')) || c == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'"' || c == b'\'' {
            out.push(lex_string(src, &mut i)?);
            continue;
        }
        if c == b'0' && matches!(bytes.get(i + 1), Some(b'x' | b'X' | b'b' | b'B')) {
            out.push(lex_radix_int(src, &mut i)?);
            continue;
        }
        if c.is_ascii_digit() {
            out.push(lex_number(src, &mut i)?);
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            out.push(lex_ident_or_keyword(src, &mut i));
            continue;
        }
        let (tok, adv) = lex_punct(c, bytes.get(i + 1).copied())?;
        out.push(tok);
        i += adv;
    }
    out.push(Tok::Eof);
    Ok(out)
}

fn lex_string(src: &str, i: &mut usize) -> Result<Tok, ScriptError> {
    let bytes = src.as_bytes();
    let quote = bytes[*i];
    *i += 1;
    let mut text = String::new();
    while *i < bytes.len() && bytes[*i] != quote {
        if bytes[*i] == b'\\' && *i + 1 < bytes.len() {
            *i += 1;
            match bytes[*i] {
                b'n' => text.push('\n'),
                b'r' => text.push('\r'),
                b't' => text.push('\t'),
                b'\\' => text.push('\\'),
                b'"' => text.push('"'),
                b'\'' => text.push('\''),
                other => text.push(other as char),
            }
            *i += 1;
        } else if let Some(ch) = src.get(*i..).and_then(|tail| tail.chars().next()) {
            text.push(ch);
            *i += ch.len_utf8();
        } else {
            break;
        }
    }
    if *i >= bytes.len() {
        return Err(ScriptError::Lex("unterminated string literal".to_string()));
    }
    *i += 1;
    Ok(Tok::Str(text))
}

fn lex_radix_int(src: &str, i: &mut usize) -> Result<Tok, ScriptError> {
    let bytes = src.as_bytes();
    let radix = if matches!(bytes[*i + 1], b'x' | b'X') {
        16
    } else {
        2
    };
    *i += 2;
    let start = *i;
    while *i < bytes.len()
        && (bytes[*i] == b'_'
            || (radix == 16 && bytes[*i].is_ascii_hexdigit())
            || (radix == 2 && matches!(bytes[*i], b'0' | b'1')))
    {
        *i += 1;
    }
    let clean: String = src
        .get(start..*i)
        .unwrap_or_default()
        .chars()
        .filter(|&ch| ch != '_')
        .collect();
    let value = u64::from_str_radix(&clean, radix)
        .map_err(|_| ScriptError::Lex("invalid hex/bin literal".to_string()))?;
    Ok(Tok::Int(i64::from_ne_bytes(value.to_ne_bytes())))
}

fn lex_number(src: &str, i: &mut usize) -> Result<Tok, ScriptError> {
    let bytes = src.as_bytes();
    let start = *i;
    let mut is_float = false;
    while *i < bytes.len() && (bytes[*i].is_ascii_digit() || bytes[*i] == b'_') {
        *i += 1;
    }
    if *i < bytes.len() && bytes[*i] == b'.' && bytes.get(*i + 1).is_some_and(u8::is_ascii_digit) {
        is_float = true;
        *i += 1;
        while *i < bytes.len() && (bytes[*i].is_ascii_digit() || bytes[*i] == b'_') {
            *i += 1;
        }
    }
    let clean: String = src
        .get(start..*i)
        .unwrap_or_default()
        .chars()
        .filter(|&ch| ch != '_')
        .collect();
    if is_float {
        let value = clean
            .parse::<f64>()
            .map_err(|_| ScriptError::Lex("invalid float literal".to_string()))?;
        Ok(Tok::Float(value))
    } else {
        let value = clean
            .parse::<i64>()
            .or_else(|_| {
                clean
                    .parse::<u64>()
                    .map(|u| i64::from_ne_bytes(u.to_ne_bytes()))
            })
            .map_err(|_| ScriptError::Lex("invalid integer literal".to_string()))?;
        Ok(Tok::Int(value))
    }
}

fn lex_ident_or_keyword(src: &str, i: &mut usize) -> Tok {
    let bytes = src.as_bytes();
    let start = *i;
    while *i < bytes.len() && (bytes[*i].is_ascii_alphanumeric() || bytes[*i] == b'_') {
        *i += 1;
    }
    match src.get(start..*i).unwrap_or_default() {
        "let" | "var" => Tok::KwLet,
        "fn" | "def" | "function" => Tok::KwFn,
        "if" => Tok::KwIf,
        "else" => Tok::KwElse,
        "while" => Tok::KwWhile,
        "for" => Tok::KwFor,
        "in" => Tok::KwIn,
        "return" => Tok::KwReturn,
        "break" => Tok::KwBreak,
        "continue" => Tok::KwContinue,
        "true" => Tok::KwTrue,
        "false" => Tok::KwFalse,
        "null" | "none" => Tok::KwNull,
        ident => Tok::Ident(ident.to_string()),
    }
}

fn lex_punct(c: u8, next: Option<u8>) -> Result<(Tok, usize), ScriptError> {
    if let Some(n) = next
        && let Some(tok) = lex_two_char_punct(c, n)
    {
        return Ok((tok, 2));
    }
    if let Some(tok) = lex_delim_punct(c).or_else(|| lex_op_punct(c)) {
        return Ok((tok, 1));
    }
    Err(ScriptError::Lex(format!(
        "unexpected character '{}'",
        c as char
    )))
}

const fn lex_two_char_punct(c: u8, next: u8) -> Option<Tok> {
    match (c, next) {
        (b'.', b'.') => Some(Tok::DotDot),
        (b'=', b'=') => Some(Tok::EqEq),
        (b'!', b'=') => Some(Tok::BangEq),
        (b'<', b'=') => Some(Tok::Le),
        (b'>', b'=') => Some(Tok::Ge),
        (b'<', b'<') => Some(Tok::Shl),
        (b'>', b'>') => Some(Tok::Shr),
        (b'&', b'&') => Some(Tok::AndAnd),
        (b'|', b'|') => Some(Tok::OrOr),
        (b'+', b'=') => Some(Tok::PlusEq),
        (b'-', b'=') => Some(Tok::MinusEq),
        (b'*', b'=') => Some(Tok::StarEq),
        (b'/', b'=') => Some(Tok::SlashEq),
        _ => None,
    }
}

const fn lex_delim_punct(c: u8) -> Option<Tok> {
    match c {
        b'.' => Some(Tok::Dot),
        b'(' => Some(Tok::LParen),
        b')' => Some(Tok::RParen),
        b'{' => Some(Tok::LBrace),
        b'}' => Some(Tok::RBrace),
        b'[' => Some(Tok::LBracket),
        b']' => Some(Tok::RBracket),
        b',' => Some(Tok::Comma),
        b';' => Some(Tok::Semi),
        _ => None,
    }
}

const fn lex_op_punct(c: u8) -> Option<Tok> {
    match c {
        b'+' => Some(Tok::Plus),
        b'-' => Some(Tok::Minus),
        b'*' => Some(Tok::Star),
        b'/' => Some(Tok::Slash),
        b'%' => Some(Tok::Percent),
        b'&' => Some(Tok::Amp),
        b'|' => Some(Tok::Pipe),
        b'^' => Some(Tok::Caret),
        b'!' => Some(Tok::Bang),
        b'=' => Some(Tok::Eq),
        b'<' => Some(Tok::Lt),
        b'>' => Some(Tok::Gt),
        _ => None,
    }
}
