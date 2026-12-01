// Pure UTF-16 cursor clamping and vertical line-step math for keyboard extensions.

const SOFT_WRAP_COLS: usize = 36;
const CONTEXT_CHAR_CAP: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CursorSelection {
    Caret,
    Range,
}

// Clamps a horizontal character `offset` strictly within the available context
// before/after the cursor and returns the exact signed UTF-16 code-unit delta
// expected by `UITextDocumentProxy.adjustTextPositionByCharacterOffset`.
pub(crate) fn clamp_cursor_offset_utf16(
    before: &str,
    after: &str,
    selection: CursorSelection,
    offset: i32,
) -> isize {
    if offset == 0 {
        return 0;
    }
    let steps = offset.unsigned_abs() as usize;
    if offset > 0 {
        if after.is_empty() {
            return match selection {
                CursorSelection::Range => 1,
                CursorSelection::Caret => 0,
            };
        }
        let units: usize = after.chars().take(steps).map(char::len_utf16).sum();
        isize::try_from(units).unwrap_or(isize::MAX)
    } else {
        if before.is_empty() {
            return match selection {
                CursorSelection::Range => -1,
                CursorSelection::Caret => 0,
            };
        }
        let units: usize = before.chars().rev().take(steps).map(char::len_utf16).sum();
        -isize::try_from(units).unwrap_or(isize::MAX)
    }
}

// Computes the signed UTF-16 code-unit delta to move `lines` visual lines
// vertically (negative = up, positive = down), honoring explicit `\n` line
// breaks and softly wrapping long single paragraphs at `SOFT_WRAP_COLS`.
// Returns `0` when already on the first (moving up) or last (moving down) line.
pub(crate) fn vertical_cursor_offset_utf16(before: &str, after: &str, lines: i32) -> isize {
    if lines == 0 {
        return 0;
    }
    let before_count = before.chars().count();
    let skip_before = before_count.saturating_sub(CONTEXT_CHAR_CAP);
    let mut full: Vec<char> = before.chars().skip(skip_before).collect();
    let start_pos = full.len();
    full.extend(after.chars().take(CONTEXT_CHAR_CAP));

    let cur_start = line_start(&full, start_pos);
    let desired_col = (start_pos - cur_start) % SOFT_WRAP_COLS;
    let mut pos = start_pos;
    let steps = lines.unsigned_abs() as usize;

    for _ in 0..steps {
        let next = if lines < 0 {
            step_line_up(&full, pos, desired_col)
        } else {
            step_line_down(&full, pos, desired_col)
        };
        if next == pos {
            break;
        }
        pos = next;
    }

    if pos > start_pos {
        let units: usize = full[start_pos..pos].iter().map(|c| c.len_utf16()).sum();
        isize::try_from(units).unwrap_or(isize::MAX)
    } else if pos < start_pos {
        let units: usize = full[pos..start_pos].iter().map(|c| c.len_utf16()).sum();
        -isize::try_from(units).unwrap_or(isize::MAX)
    } else {
        0
    }
}

fn line_start(chars: &[char], pos: usize) -> usize {
    chars[..pos]
        .iter()
        .rposition(|&c| c == '\n')
        .map_or(0, |idx| idx + 1)
}

fn line_end(chars: &[char], pos: usize) -> usize {
    chars[pos..]
        .iter()
        .position(|&c| c == '\n')
        .map_or(chars.len(), |rel| pos + rel)
}

fn step_line_up(chars: &[char], pos: usize, desired_col: usize) -> usize {
    let cur_start = line_start(chars, pos);
    let col_in_line = pos - cur_start;
    if col_in_line >= SOFT_WRAP_COLS {
        let prev_row = (col_in_line / SOFT_WRAP_COLS) - 1;
        return cur_start + prev_row * SOFT_WRAP_COLS + desired_col;
    }
    if cur_start == 0 {
        return pos;
    }
    let prev_nl = cur_start - 1;
    let prev_start = line_start(chars, prev_nl);
    let prev_len = prev_nl - prev_start;
    if prev_len <= SOFT_WRAP_COLS {
        return prev_start + desired_col.min(prev_len);
    }
    let last_row = (prev_len - 1) / SOFT_WRAP_COLS;
    let row_start = prev_start + last_row * SOFT_WRAP_COLS;
    (row_start + desired_col).min(prev_nl)
}

fn step_line_down(chars: &[char], pos: usize, desired_col: usize) -> usize {
    let cur_start = line_start(chars, pos);
    let cur_end = line_end(chars, pos);
    let col_in_line = pos - cur_start;
    let next_row_start = cur_start + (col_in_line / SOFT_WRAP_COLS + 1) * SOFT_WRAP_COLS;
    if next_row_start < cur_end {
        return (next_row_start + desired_col).min(cur_end);
    }
    if cur_end == chars.len() {
        return pos;
    }
    let next_start = cur_end + 1;
    let next_end = line_end(chars, next_start);
    next_start + desired_col.min(next_end - next_start)
}

#[cfg(test)]
#[path = "tests/cursor_move_tests.rs"]
mod tests;

// Signed UTF-16 delta to jump to the start of the current line in `before`.
pub(crate) fn line_home_offset_utf16(before: &str) -> isize {
    let tail = before.rsplit_once('\n').map_or(before, |(_, line)| line);
    let units: usize = tail.chars().map(char::len_utf16).sum();
    -isize::try_from(units).unwrap_or(isize::MAX)
}

// Signed UTF-16 delta to jump to the end of the current line in `after`.
pub(crate) fn line_end_offset_utf16(after: &str) -> isize {
    let head = after.split_once('\n').map_or(after, |(line, _)| line);
    let units: usize = head.chars().map(char::len_utf16).sum();
    isize::try_from(units).unwrap_or(isize::MAX)
}

// Encodes `ch` combined with `modifiers` as a terminal control/escape string
// for platforms without direct hardware `KeyEvent` injection (such as iOS).
pub(crate) fn modified_char_sequence(
    ch: char,
    modifiers: crate::input_method::KeyModifiers,
) -> String {
    let base = if modifiers.ctrl {
        let upper = ch.to_ascii_uppercase();
        if ('@'..='_').contains(&upper) {
            ((upper as u8) & 0x1f) as char
        } else {
            ch
        }
    } else if modifiers.shift {
        ch.to_ascii_uppercase()
    } else {
        ch
    };
    let mut out = String::with_capacity(2);
    if modifiers.alt || modifiers.meta {
        out.push('\x1b');
    }
    out.push(base);
    out
}

// Encodes xterm/VT220 escape sequences for F1-F12 and Insert (with optional
// CSI modifier code `1 + shift + 2*alt + 4*ctrl + 8*meta`) for iOS terminals.
#[cfg_attr(
    not(any(test, all(feature = "ios", target_os = "ios"))),
    allow(dead_code)
)]
pub(crate) fn special_key_sequence(
    key: crate::input_method::SpecialKey,
    modifiers: crate::input_method::KeyModifiers,
) -> Option<String> {
    use crate::input_method::SpecialKey;
    let mod_param = 1
        + u8::from(modifiers.shift)
        + 2 * u8::from(modifiers.alt)
        + 4 * u8::from(modifiers.ctrl)
        + 8 * u8::from(modifiers.meta);
    let ss3 = match key {
        SpecialKey::F1 => Some('P'),
        SpecialKey::F2 => Some('Q'),
        SpecialKey::F3 => Some('R'),
        SpecialKey::F4 => Some('S'),
        _ => None,
    };
    if let Some(code) = ss3 {
        return Some(if mod_param == 1 {
            format!("\x1bO{code}")
        } else {
            format!("\x1b[1;{mod_param}{code}")
        });
    }
    let tilde = match key {
        SpecialKey::Insert => Some(2u8),
        SpecialKey::F5 => Some(15),
        SpecialKey::F6 => Some(17),
        SpecialKey::F7 => Some(18),
        SpecialKey::F8 => Some(19),
        SpecialKey::F9 => Some(20),
        SpecialKey::F10 => Some(21),
        SpecialKey::F11 => Some(23),
        SpecialKey::F12 => Some(24),
        _ => None,
    };
    tilde.map(|n| {
        if mod_param == 1 {
            format!("\x1b[{n}~")
        } else {
            format!("\x1b[{n};{mod_param}~")
        }
    })
}
