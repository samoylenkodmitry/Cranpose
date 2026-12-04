// Pure UTF-16 cursor clamping and serialized async-XPC navigation for keyboard extensions.
#![cfg_attr(
    not(any(test, all(feature = "ios", target_os = "ios"))),
    allow(dead_code)
)]

use std::collections::VecDeque;

use web_time::{Duration, Instant};

const SOFT_WRAP_COLS: usize = 36;
const CONTEXT_CHAR_CAP: usize = 512;
// Failsafe wait for UIKit's async `textDidChange:` after an `adjustTextPositionByCharacterOffset`
// call (real UIKit replies in ~2-13 ms; WKWebView / Gmail can take longer before replying).
pub(crate) const XPC_SYNC_TIMEOUT: Duration = Duration::from_millis(120);
const MAX_QUEUED_OPS: usize = 64;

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
#[cfg(test)]
pub(crate) fn vertical_cursor_offset_utf16(before: &str, after: &str, lines: i32) -> isize {
    vertical_cursor_offset_utf16_with_col(before, after, lines, None)
}

fn vertical_cursor_offset_utf16_with_col(
    before: &str,
    after: &str,
    lines: i32,
    sticky_col: Option<usize>,
) -> isize {
    if lines == 0 {
        return 0;
    }
    let before_count = before.chars().count();
    let skip_before = before_count.saturating_sub(CONTEXT_CHAR_CAP);
    let mut full: Vec<char> = before.chars().skip(skip_before).collect();
    let start_pos = full.len();
    full.extend(after.chars().take(CONTEXT_CHAR_CAP));

    let cur_start = line_start(&full, start_pos);
    let cur_end = line_end(&full, start_pos);
    let cur_len = cur_end - cur_start;
    let col = start_pos - cur_start;
    let natural_col = if cur_len > SOFT_WRAP_COLS {
        col % SOFT_WRAP_COLS
    } else {
        col
    };
    let desired_col = sticky_col.unwrap_or(natural_col);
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
    let cur_end = line_end(chars, pos);
    let cur_len = cur_end - cur_start;
    let col_in_line = pos - cur_start;
    if cur_len > SOFT_WRAP_COLS && col_in_line >= SOFT_WRAP_COLS {
        let prev_row = (col_in_line / SOFT_WRAP_COLS) - 1;
        return cur_start + prev_row * SOFT_WRAP_COLS + desired_col.min(SOFT_WRAP_COLS - 1);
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

// Whether a text field's input traits strongly indicate a single-line control
// (such as URL, email, phone, or numeric inputs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldLineMode {
    Multiline,
    SingleLineHint,
}

// Minimal text-proxy cursor interface shared by UIKit's `UITextDocumentProxy`
// and unit tests covering truncated/async proxy implementations.
pub(crate) trait TextProxyCursor {
    fn before(&self) -> String;
    fn after(&self) -> String;
    fn selection(&self) -> CursorSelection;
    fn adjust(&self, offset_utf16: isize);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CursorOp {
    Horizontal(i32),
    Vertical(i32),
}

impl CursorOp {
    fn is_backward(self) -> bool {
        matches!(self, Self::Horizontal(n) | Self::Vertical(n) if n < 0)
    }

    fn is_forward(self) -> bool {
        matches!(self, Self::Horizontal(n) | Self::Vertical(n) if n > 0)
    }

    fn is_up(self) -> bool {
        matches!(self, Self::Vertical(n) if n < 0)
    }

    fn is_down(self) -> bool {
        matches!(self, Self::Vertical(n) if n > 0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingAlign {
    FromEnd(usize),
    FromStart(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlightKind {
    HorizontalIntra,
    VerticalUpCross,
    VerticalDownCross,
    VerticalIntra,
    Align,
}

#[derive(Clone, Debug)]
struct InFlightAdjust {
    id: u64,
    kind: FlightKind,
    sent_at: Instant,
    pre_before: String,
    pre_after: String,
}

// Per-session serialized async-XPC cursor navigator for UIKit's `UITextDocumentProxy`.
// Keeps at most one `adjustTextPositionByCharacterOffset` in flight at any instant,
// queueing subsequent horizontal and vertical moves in FIFO order until UIKit's
// `textDidChange:` delivers the host-confirmed `(before, after)` context (~2-13 ms).
#[derive(Clone, Debug, Default)]
pub(crate) struct CursorNavigator {
    target_col: Option<usize>,
    saw_newline: bool,
    at_bof_char: bool,
    at_eof_char: bool,
    at_top_line: bool,
    at_bottom_line: bool,
    mode: Option<FieldLineMode>,
    next_flight_id: u64,
    in_flight: Option<InFlightAdjust>,
    pending_align: Option<PendingAlign>,
    queue: VecDeque<CursorOp>,
    last_context: Option<(String, String)>,
    // Host-confirmed `(before, after)` restored if an in-flight move timed out
    // without a `textDidChange:` reply (so a locally-sliced proxy cache cannot
    // corrupt the next delta).
    fallback_context: Option<(String, String)>,
}

impl CursorNavigator {
    pub(crate) fn reset_session(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn reset_navigation(&mut self) {
        self.target_col = None;
        self.at_bof_char = false;
        self.at_eof_char = false;
        self.at_top_line = false;
        self.at_bottom_line = false;
        self.in_flight = None;
        self.pending_align = None;
        self.queue.clear();
        self.last_context = None;
        self.fallback_context = None;
    }

    pub(crate) fn note_context(&mut self, before: &str, after: &str) {
        if before.contains('\n') || after.contains('\n') {
            self.saw_newline = true;
        }
    }

    pub(crate) fn in_flight_id(&self) -> Option<u64> {
        self.in_flight.as_ref().map(|flight| flight.id)
    }

    fn enqueue(&mut self, op: CursorOp) {
        match (self.queue.back_mut(), op) {
            (Some(CursorOp::Horizontal(prev)), CursorOp::Horizontal(add))
                if prev.signum() == add.signum() =>
            {
                *prev = prev.saturating_add(add);
            }
            (Some(CursorOp::Vertical(prev)), CursorOp::Vertical(add))
                if prev.signum() == add.signum() =>
            {
                *prev = prev.saturating_add(add);
            }
            _ => {
                if self.queue.len() < MAX_QUEUED_OPS {
                    self.queue.push_back(op);
                }
            }
        }
    }

    fn send_adjust(
        &mut self,
        proxy: &impl TextProxyCursor,
        delta: isize,
        kind: FlightKind,
        pre_before: String,
        pre_after: String,
    ) {
        self.next_flight_id = self.next_flight_id.wrapping_add(1).max(1);
        self.in_flight = Some(InFlightAdjust {
            id: self.next_flight_id,
            kind,
            sent_at: Instant::now(),
            pre_before,
            pre_after,
        });
        proxy.adjust(delta);
    }

    fn expire_if_timed_out(&mut self) {
        if self
            .in_flight
            .as_ref()
            .is_some_and(|flight| flight.sent_at.elapsed() >= XPC_SYNC_TIMEOUT)
            && let Some(flight) = self.in_flight.take()
        {
            self.pending_align = None;
            if matches!(
                flight.kind,
                FlightKind::VerticalUpCross | FlightKind::VerticalDownCross
            ) {
                self.fallback_context = Some((flight.pre_before, flight.pre_after));
            } else {
                // Never replay stale queued burst moves against pre-move context when
                // a host drops `textDidChange:` after an intra-line move (otherwise a
                // left swipe reaching index 0 can fire another `-k` before letter 0).
                self.queue.clear();
            }
        }
    }

    fn drop_leading_blocked(&mut self, match_fn: impl Fn(CursorOp) -> bool) {
        while self.queue.front().copied().is_some_and(&match_fn) {
            self.queue.pop_front();
        }
    }
}

fn utf16_len(s: &str) -> isize {
    let units: usize = s.chars().map(char::len_utf16).sum();
    isize::try_from(units).unwrap_or(isize::MAX)
}

fn current_line_tail_chars(before: &str) -> usize {
    before
        .rsplit_once('\n')
        .map_or(before, |(_, line)| line)
        .chars()
        .count()
}

fn current_line_head_chars(after: &str) -> usize {
    after
        .split_once('\n')
        .map_or(after, |(line, _)| line)
        .chars()
        .count()
}

fn align_from_line_end_delta(before: &str, desired_col: usize) -> isize {
    let line = before.rsplit_once('\n').map_or(before, |(_, tail)| tail);
    let len = line.chars().count();
    let row_start = if len > SOFT_WRAP_COLS {
        ((len - 1) / SOFT_WRAP_COLS) * SOFT_WRAP_COLS
    } else {
        0
    };
    let target = (row_start + desired_col).min(len);
    if target < len {
        let back: usize = line.chars().skip(target).map(char::len_utf16).sum();
        -isize::try_from(back).unwrap_or(isize::MAX)
    } else {
        0
    }
}

fn align_from_line_start_delta(after: &str, desired_col: usize) -> isize {
    let line = after.split_once('\n').map_or(after, |(head, _)| head);
    let target = desired_col.min(line.chars().count());
    if target > 0 {
        let forward: usize = line.chars().take(target).map(char::len_utf16).sum();
        isize::try_from(forward).unwrap_or(isize::MAX)
    } else {
        0
    }
}

// Whether `before` already holds the previous line's own characters (or an
// explicit empty previous line like `"\n\n"`), rather than stopping right at
// a single leading `'\n'`.
fn before_has_previous_line_body(before: &str) -> bool {
    let Some(nl) = before.rfind('\n') else {
        return false;
    };
    nl > 0
}

// Whether `after` already holds the next line's own characters (or an explicit
// empty next line like `"\n\n"`), rather than stopping right after a trailing `'\n'`.
fn after_has_next_line_body(after: &str) -> bool {
    let Some(nl) = after.find('\n') else {
        return false;
    };
    nl + 1 < after.len()
}

struct CursorSnapshot {
    before: String,
    after: String,
    selection: CursorSelection,
}

fn dispatch_horizontal_left(
    proxy: &impl TextProxyCursor,
    nav: &mut CursorNavigator,
    snap: CursorSnapshot,
    offset: i32,
) {
    let steps = offset.unsigned_abs() as usize;
    nav.at_eof_char = false;
    nav.at_bottom_line = false;
    if snap.before.is_empty() {
        if snap.selection == CursorSelection::Range {
            if steps > 1 {
                nav.queue.push_front(CursorOp::Horizontal(offset + 1));
            }
            nav.send_adjust(
                proxy,
                -1,
                FlightKind::HorizontalIntra,
                snap.before,
                snap.after,
            );
            return;
        }
        // Never issue an out-of-bounds `-1` probe past empty `before`: in WKWebView
        // and custom UITextInput hosts it corrupts or drops the DOM caret, whereas
        // multiline UIKit text views already report `before == "\n"` at col 0 of
        // line > 0 so horizontal crossing back across newlines stays non-empty.
        nav.at_bof_char = true;
        nav.drop_leading_blocked(CursorOp::is_backward);
        return;
    }
    let before_chars = snap.before.chars().count();
    let take = steps.min(before_chars);
    let units: usize = snap
        .before
        .chars()
        .rev()
        .take(take)
        .map(char::len_utf16)
        .sum();
    let delta = -isize::try_from(units).unwrap_or(isize::MAX);
    if snap.before.chars().rev().take(take).any(|c| c == '\n') {
        nav.at_top_line = false;
    }
    // Only queue excess horizontal steps past `before` when `before` looks like a
    // truncated context window or line boundary; on a short line this move already
    // reaches index 0 and queueing excess steps risks overshooting before letter 0.
    if steps > take && (before_chars >= 64 || snap.before.starts_with('\n')) {
        let rem = i32::try_from(steps - take).unwrap_or(i32::MAX);
        nav.queue.push_front(CursorOp::Horizontal(-rem));
    }
    if delta != 0 {
        nav.send_adjust(
            proxy,
            delta,
            FlightKind::HorizontalIntra,
            snap.before,
            snap.after,
        );
    }
}

fn dispatch_horizontal_right(
    proxy: &impl TextProxyCursor,
    nav: &mut CursorNavigator,
    snap: CursorSnapshot,
    offset: i32,
) {
    let steps = usize::try_from(offset).unwrap_or(0);
    nav.at_bof_char = false;
    nav.at_top_line = false;
    if snap.after.is_empty() {
        if snap.selection == CursorSelection::Range {
            if steps > 1 {
                nav.queue.push_front(CursorOp::Horizontal(offset - 1));
            }
            nav.send_adjust(
                proxy,
                1,
                FlightKind::HorizontalIntra,
                snap.before,
                snap.after,
            );
            return;
        }
        // Never issue an out-of-bounds `+1` probe past empty `after`: in Safari /
        // WKWebView and custom UITextInput editors, adjusting past the last word
        // loses the caret/selection completely. Vertical swipes handle line crossing.
        nav.at_eof_char = true;
        nav.drop_leading_blocked(CursorOp::is_forward);
        return;
    }
    let after_chars = snap.after.chars().count();
    let take = steps.min(after_chars);
    let units: usize = snap.after.chars().take(take).map(char::len_utf16).sum();
    let delta = isize::try_from(units).unwrap_or(isize::MAX);
    if snap.after.chars().take(take).any(|c| c == '\n') {
        nav.at_bottom_line = false;
    }
    if steps > take && (after_chars >= 64 || snap.after.ends_with('\n')) {
        let rem = i32::try_from(steps - take).unwrap_or(i32::MAX);
        nav.queue.push_front(CursorOp::Horizontal(rem));
    }
    if delta != 0 {
        nav.send_adjust(
            proxy,
            delta,
            FlightKind::HorizontalIntra,
            snap.before,
            snap.after,
        );
    }
}

fn dispatch_horizontal(
    proxy: &impl TextProxyCursor,
    nav: &mut CursorNavigator,
    snap: CursorSnapshot,
    offset: i32,
) {
    nav.target_col = None;
    nav.pending_align = None;
    if offset < 0 {
        dispatch_horizontal_left(proxy, nav, snap, offset);
    } else if offset > 0 {
        dispatch_horizontal_right(proxy, nav, snap, offset);
    }
}

fn send_vertical_intra(
    proxy: &impl TextProxyCursor,
    nav: &mut CursorNavigator,
    snap: CursorSnapshot,
    dir: i32,
    desired_col: usize,
    remaining: i32,
) {
    let delta =
        vertical_cursor_offset_utf16_with_col(&snap.before, &snap.after, dir, Some(desired_col));
    if delta != 0 {
        if remaining != 0 {
            nav.queue.push_front(CursorOp::Vertical(remaining));
        }
        nav.send_adjust(
            proxy,
            delta,
            FlightKind::VerticalIntra,
            snap.before,
            snap.after,
        );
    }
}

fn dispatch_vertical_up(
    proxy: &impl TextProxyCursor,
    nav: &mut CursorNavigator,
    mode: FieldLineMode,
    snap: CursorSnapshot,
    desired_col: usize,
    remaining: i32,
) {
    nav.at_eof_char = false;
    nav.at_bottom_line = false;
    let col = current_line_tail_chars(&snap.before);
    let cur_len = col + current_line_head_chars(&snap.after);
    if (cur_len > SOFT_WRAP_COLS && col >= SOFT_WRAP_COLS)
        || before_has_previous_line_body(&snap.before)
    {
        send_vertical_intra(proxy, nav, snap, -1, desired_col, remaining);
        return;
    }
    let delta = if snap.before.starts_with('\n') {
        nav.at_top_line = false;
        nav.at_bof_char = false;
        -utf16_len(&snap.before)
    } else if snap.before.is_empty() && !snap.after.is_empty() {
        // Real UIKit reports `before == "\n"` at col 0 of any line > 0; an empty
        // `before` with text after it is BOF (right before the first letter), so
        // never emit `-1` before the first character.
        nav.at_top_line = true;
        nav.at_bof_char = true;
        return;
    } else {
        if nav.at_top_line
            || nav.at_bof_char
            || (mode == FieldLineMode::SingleLineHint && !nav.saw_newline)
        {
            return;
        }
        -(utf16_len(&snap.before) + 1)
    };
    if remaining != 0 {
        nav.queue.push_front(CursorOp::Vertical(remaining));
    }
    nav.pending_align = Some(PendingAlign::FromEnd(desired_col));
    nav.send_adjust(
        proxy,
        delta,
        FlightKind::VerticalUpCross,
        snap.before,
        snap.after,
    );
}

fn dispatch_vertical_down(
    proxy: &impl TextProxyCursor,
    nav: &mut CursorNavigator,
    mode: FieldLineMode,
    snap: CursorSnapshot,
    desired_col: usize,
    remaining: i32,
) {
    nav.at_bof_char = false;
    nav.at_top_line = false;
    let col = current_line_tail_chars(&snap.before);
    let cur_len = col + current_line_head_chars(&snap.after);
    let next_row = (col / SOFT_WRAP_COLS + 1) * SOFT_WRAP_COLS;
    if next_row < cur_len || after_has_next_line_body(&snap.after) {
        send_vertical_intra(proxy, nav, snap, 1, desired_col, remaining);
        return;
    }
    let delta = if snap.after.ends_with('\n') {
        nav.at_bottom_line = false;
        nav.at_eof_char = false;
        utf16_len(&snap.after)
    } else {
        if nav.at_bottom_line
            || nav.at_eof_char
            || (mode == FieldLineMode::SingleLineHint && !nav.saw_newline)
        {
            return;
        }
        utf16_len(&snap.after) + 1
    };
    if remaining != 0 {
        nav.queue.push_front(CursorOp::Vertical(remaining));
    }
    nav.pending_align = Some(PendingAlign::FromStart(desired_col));
    nav.send_adjust(
        proxy,
        delta,
        FlightKind::VerticalDownCross,
        snap.before,
        snap.after,
    );
}

fn dispatch_vertical(
    proxy: &impl TextProxyCursor,
    nav: &mut CursorNavigator,
    mode: FieldLineMode,
    snap: CursorSnapshot,
    lines: i32,
) {
    nav.pending_align = None;
    if lines == 0 {
        return;
    }
    let col = current_line_tail_chars(&snap.before);
    let cur_len = col + current_line_head_chars(&snap.after);
    let natural_col = if cur_len > SOFT_WRAP_COLS {
        col % SOFT_WRAP_COLS
    } else {
        col
    };
    let desired_col = nav.target_col.unwrap_or(natural_col);
    nav.target_col = Some(desired_col);
    let remaining = lines - lines.signum();
    if lines < 0 {
        dispatch_vertical_up(proxy, nav, mode, snap, desired_col, remaining);
    } else {
        dispatch_vertical_down(proxy, nav, mode, snap, desired_col, remaining);
    }
}

fn pump_queue(proxy: &impl TextProxyCursor, nav: &mut CursorNavigator, mode: FieldLineMode) {
    while nav.in_flight.is_none() {
        // Run deferred column alignment before finishing or before a queued horizontal
        // move, but skip it when another vertical line step is immediately queued.
        if !matches!(nav.queue.front(), Some(CursorOp::Vertical(_)))
            && let Some(align) = nav.pending_align.take()
        {
            let before = proxy.before();
            let after = proxy.after();
            nav.note_context(&before, &after);
            let delta = match align {
                PendingAlign::FromEnd(col) if after.is_empty() || after.starts_with('\n') => {
                    align_from_line_end_delta(&before, col)
                }
                PendingAlign::FromStart(col) if before.is_empty() || before.ends_with('\n') => {
                    align_from_line_start_delta(&after, col)
                }
                _ => 0,
            };
            if delta != 0 {
                nav.send_adjust(proxy, delta, FlightKind::Align, before, after);
                return;
            }
            continue;
        }

        let Some(op) = nav.queue.pop_front() else {
            return;
        };
        let (before, after) = nav
            .fallback_context
            .take()
            .unwrap_or_else(|| (proxy.before(), proxy.after()));
        let selection = proxy.selection();
        nav.note_context(&before, &after);
        nav.last_context = Some((before.clone(), after.clone()));
        let snap = CursorSnapshot {
            before,
            after,
            selection,
        };

        match op {
            CursorOp::Horizontal(offset) => dispatch_horizontal(proxy, nav, snap, offset),
            CursorOp::Vertical(lines) => dispatch_vertical(proxy, nav, mode, snap, lines),
        }
    }
}

// Moves the cursor horizontally through `proxy` by `offset` characters, queueing
// cleanly while an earlier async-XPC `adjustTextPositionByCharacterOffset` is in flight.
pub(crate) fn step_horizontal_proxy(
    proxy: &impl TextProxyCursor,
    nav: &mut CursorNavigator,
    mode: FieldLineMode,
    offset: i32,
) -> Option<u64> {
    if offset == 0 {
        return nav.in_flight_id();
    }
    nav.mode = Some(mode);
    nav.expire_if_timed_out();
    nav.enqueue(CursorOp::Horizontal(offset));
    pump_queue(proxy, nav, mode);
    nav.in_flight_id()
}

// Moves the cursor vertically through `proxy` by `lines` lines (negative = up,
// positive = down). Keeps at most one `adjust` in flight and aligns to the sticky
// column once the destination line's context arrives via `on_proxy_context_updated`.
pub(crate) fn step_vertical_proxy(
    proxy: &impl TextProxyCursor,
    nav: &mut CursorNavigator,
    mode: FieldLineMode,
    lines: i32,
) -> Option<u64> {
    if lines == 0 {
        return nav.in_flight_id();
    }
    nav.mode = Some(mode);
    nav.expire_if_timed_out();
    nav.enqueue(CursorOp::Vertical(lines));
    pump_queue(proxy, nav, mode);
    nav.in_flight_id()
}

fn latch_boundary_if_unchanged(
    nav: &mut CursorNavigator,
    flight: &InFlightAdjust,
    before: &str,
    after: &str,
) {
    if before != flight.pre_before || after != flight.pre_after {
        return;
    }
    let has_after_body = !after.is_empty() && !after.starts_with('\n');
    let has_before_body = !before.is_empty() && !before.ends_with('\n');
    match flight.kind {
        FlightKind::VerticalUpCross if has_after_body => {
            nav.at_top_line = true;
            nav.pending_align = None;
            nav.drop_leading_blocked(CursorOp::is_up);
        }
        FlightKind::VerticalDownCross if has_before_body => {
            nav.at_bottom_line = true;
            nav.pending_align = None;
            nav.drop_leading_blocked(CursorOp::is_down);
        }
        _ => {}
    }
}

// Called from UIKit's `textDidChange:` once the host app delivers updated
// `(before, after)` context after an `adjustTextPositionByCharacterOffset`.
pub(crate) fn on_proxy_context_updated(
    proxy: &impl TextProxyCursor,
    nav: &mut CursorNavigator,
    mode: FieldLineMode,
) -> Option<u64> {
    let before = proxy.before();
    let after = proxy.after();
    nav.fallback_context = None;
    nav.note_context(&before, &after);
    let prev_ctx = nav.last_context.replace((before.clone(), after.clone()));

    let Some(flight) = nav.in_flight.take() else {
        if prev_ctx
            .as_ref()
            .is_some_and(|(prev_b, prev_a)| prev_b != &before || prev_a != &after)
        {
            // External selection or text change (e.g. user tapped elsewhere in the field).
            nav.target_col = None;
            nav.at_bof_char = false;
            nav.at_eof_char = false;
            nav.at_top_line = false;
            nav.at_bottom_line = false;
            nav.pending_align = None;
        }
        return None;
    };

    latch_boundary_if_unchanged(nav, &flight, &before, &after);
    let effective_mode = nav.mode.unwrap_or(mode);
    pump_queue(proxy, nav, effective_mode);
    nav.in_flight_id()
}

// Failsafe timeout callback if a custom third-party host suppresses `textDidChange:`
// after an `adjustTextPositionByCharacterOffset` call.
pub(crate) fn on_proxy_timeout(
    proxy: &impl TextProxyCursor,
    nav: &mut CursorNavigator,
    mode: FieldLineMode,
    flight_id: u64,
) -> Option<u64> {
    if nav.in_flight.as_ref().is_none_or(|f| f.id != flight_id) {
        return None;
    }
    if let Some(flight) = nav.in_flight.take() {
        let pre_before = flight.pre_before.clone();
        let pre_after = flight.pre_after.clone();
        latch_boundary_if_unchanged(nav, &flight, &pre_before, &pre_after);
        if matches!(
            flight.kind,
            FlightKind::VerticalUpCross | FlightKind::VerticalDownCross
        ) {
            nav.fallback_context = Some((pre_before, pre_after));
        } else {
            // Do not replay stale queued steps against pre-move text when a host
            // suppresses `textDidChange:` after an intra-line adjust.
            nav.queue.clear();
            let cur_before = proxy.before();
            let cur_after = proxy.after();
            if cur_before.is_empty() {
                nav.at_bof_char = true;
            }
            if cur_after.is_empty() {
                nav.at_eof_char = true;
            }
        }
    }
    nav.pending_align = None;
    let effective_mode = nav.mode.unwrap_or(mode);
    pump_queue(proxy, nav, effective_mode);
    nav.in_flight_id()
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
