use std::cell::{Cell, RefCell};

use super::{
    CursorNavigator, CursorSelection, FieldLineMode, TextProxyCursor, clamp_cursor_offset_utf16,
    line_end_offset_utf16, line_home_offset_utf16, modified_char_sequence,
    on_proxy_context_updated, on_proxy_timeout, special_key_sequence, step_horizontal_proxy,
    step_vertical_proxy, vertical_cursor_offset_utf16,
};
use crate::input_method::KeyModifiers;

#[test]
fn horizontal_clamp_never_overshoots_start_or_end() {
    assert_eq!(
        clamp_cursor_offset_utf16("hello", "", CursorSelection::Caret, 1),
        0
    );
    assert_eq!(
        clamp_cursor_offset_utf16("hello", "", CursorSelection::Caret, 5),
        0
    );
    assert_eq!(
        clamp_cursor_offset_utf16("", "hello", CursorSelection::Caret, -1),
        0
    );
    assert_eq!(
        clamp_cursor_offset_utf16("", "hello", CursorSelection::Caret, -5),
        0
    );
    // Active selection at end or start still gets a 1-unit collapse step.
    assert_eq!(
        clamp_cursor_offset_utf16("hello", "", CursorSelection::Range, 1),
        1
    );
    assert_eq!(
        clamp_cursor_offset_utf16("", "hello", CursorSelection::Range, -1),
        -1
    );
    // Clamps to available chars and counts UTF-16 surrogate pairs accurately.
    assert_eq!(
        clamp_cursor_offset_utf16("hi", "a😀b", CursorSelection::Caret, 2),
        3
    );
    assert_eq!(
        clamp_cursor_offset_utf16("hi", "a😀b", CursorSelection::Caret, 10),
        4
    );
    assert_eq!(
        clamp_cursor_offset_utf16("a😀b", "hi", CursorSelection::Caret, -2),
        -3
    );
    assert_eq!(
        clamp_cursor_offset_utf16("a😀b", "hi", CursorSelection::Caret, -10),
        -4
    );
}

#[test]
fn vertical_moves_across_newlines_and_preserves_column() {
    assert_eq!(vertical_cursor_offset_utf16("hello\nworld", "", -1), -6);
    assert_eq!(vertical_cursor_offset_utf16("hi\nworld", "", -1), -6);
    assert_eq!(vertical_cursor_offset_utf16("one\n\nthree", "", -1), -6);
    assert_eq!(vertical_cursor_offset_utf16("one\n\nthree", "", -2), -7);
    assert_eq!(vertical_cursor_offset_utf16("hello", "\nworld", 1), 6);
    assert_eq!(vertical_cursor_offset_utf16("hello", "\nhi", 1), 3);
    assert_eq!(vertical_cursor_offset_utf16("a😀b\nc", "def", -1), -5);
}

#[test]
fn vertical_stays_put_on_single_short_line_and_wraps_long_paragraphs() {
    assert_eq!(vertical_cursor_offset_utf16("hello", "", -1), 0);
    assert_eq!(vertical_cursor_offset_utf16("hello", "", 1), 0);
    assert_eq!(vertical_cursor_offset_utf16("", "hello", -1), 0);
    assert_eq!(vertical_cursor_offset_utf16("", "hello", 1), 0);

    let long_before = "a".repeat(42);
    assert_eq!(vertical_cursor_offset_utf16(&long_before, "", -1), -36);
    let long_after = "b".repeat(42);
    assert_eq!(vertical_cursor_offset_utf16("abc", &long_after, 1), 36);
}

#[test]
fn home_end_and_modified_sequences_encode_terminal_controls() {
    assert_eq!(line_home_offset_utf16("first\nhello"), -5);
    assert_eq!(line_home_offset_utf16("a😀b"), -4);
    assert_eq!(line_home_offset_utf16("first\n"), 0);
    assert_eq!(line_end_offset_utf16("world\nnext"), 5);
    assert_eq!(line_end_offset_utf16("a😀b\n"), 4);
    assert_eq!(line_end_offset_utf16("\nnext"), 0);

    let ctrl = KeyModifiers {
        ctrl: true,
        alt: false,
        shift: false,
        meta: false,
    };
    let alt = KeyModifiers {
        ctrl: false,
        alt: true,
        shift: false,
        meta: false,
    };
    let ctrl_alt = KeyModifiers {
        ctrl: true,
        alt: true,
        shift: false,
        meta: false,
    };
    let meta = KeyModifiers {
        ctrl: false,
        alt: false,
        shift: false,
        meta: true,
    };
    assert_eq!(modified_char_sequence('c', ctrl), "\x03");
    assert_eq!(modified_char_sequence('d', ctrl), "\x04");
    assert_eq!(modified_char_sequence('z', ctrl), "\x1a");
    assert_eq!(modified_char_sequence('f', alt), "\x1bf");
    assert_eq!(modified_char_sequence('l', ctrl_alt), "\x1b\x0c");
    assert_eq!(modified_char_sequence('x', meta), "\x1bx");

    use crate::input_method::SpecialKey;
    assert_eq!(
        special_key_sequence(SpecialKey::F1, KeyModifiers::default()).as_deref(),
        Some("\x1bOP")
    );
    assert_eq!(
        special_key_sequence(SpecialKey::F4, alt).as_deref(),
        Some("\x1b[1;3S")
    );
    assert_eq!(
        special_key_sequence(SpecialKey::F5, KeyModifiers::default()).as_deref(),
        Some("\x1b[15~")
    );
    assert_eq!(
        special_key_sequence(SpecialKey::F12, ctrl).as_deref(),
        Some("\x1b[24;5~")
    );
    assert_eq!(
        special_key_sequence(SpecialKey::Insert, KeyModifiers::default()).as_deref(),
        Some("\x1b[2~")
    );
}

#[derive(Clone, Copy)]
enum ProxyStyle {
    // Full document context before and after the cursor.
    Full,
    // Exact real iOS 26.0 UIKit `_UITextDocumentInterface` model verified on
    // `UITextView` and `UITextField`:
    // - `before` holds current line before cursor, or `"\n"` at line>0 col 0, or `""` at BOF.
    // - `after` holds current line after cursor, NEVER including a trailing `'\n'`.
    // - `adjust` slices only the local cache synchronously and ALWAYS schedules an
    //   async `textDidChange:` callback (even when the host ignores OOB offsets).
    RealUiKit {
        ignore_oob: bool,
    },
    // Harsher hypothetical proxy omitting `\n` on both sides, with optional OOB reply drop.
    UiKitNoNl {
        ignore_oob: bool,
        drop_oob_ack: bool,
    },
}

struct MockProxy {
    units: Vec<u16>,
    host_pos: Cell<usize>,
    local_pos: Cell<usize>,
    vis_start: Cell<usize>,
    vis_end: Cell<usize>,
    style: ProxyStyle,
    adjust_log: RefCell<Vec<isize>>,
    xpc_dirty: Cell<bool>,
}

impl MockProxy {
    fn new(text: &str, char_pos: usize, style: ProxyStyle) -> Self {
        let units: Vec<u16> = text.encode_utf16().collect();
        let u16_pos: usize = text.chars().take(char_pos).map(char::len_utf16).sum();
        let proxy = Self {
            units,
            host_pos: Cell::new(u16_pos),
            local_pos: Cell::new(u16_pos),
            vis_start: Cell::new(0),
            vis_end: Cell::new(0),
            style,
            adjust_log: RefCell::new(Vec::new()),
            xpc_dirty: Cell::new(false),
        };
        proxy.refresh_window();
        proxy
    }

    fn refresh_window(&self) {
        let pos = self.host_pos.get();
        self.local_pos.set(pos);
        match self.style {
            ProxyStyle::Full => {
                self.vis_start.set(0);
                self.vis_end.set(self.units.len());
            }
            ProxyStyle::RealUiKit { .. } | ProxyStyle::UiKitNoNl { .. } => {
                let mut start = pos;
                while start > 0 && self.units[start - 1] != b'\n' as u16 {
                    start -= 1;
                }
                if matches!(self.style, ProxyStyle::RealUiKit { .. })
                    && start == pos
                    && start > 0
                    && self.units[start - 1] == b'\n' as u16
                {
                    start -= 1;
                }
                let mut end = pos;
                while end < self.units.len() && self.units[end] != b'\n' as u16 {
                    end += 1;
                }
                self.vis_start.set(start);
                self.vis_end.set(end);
            }
        }
        self.xpc_dirty.set(false);
    }

    // Delivers async `textDidChange:` callbacks (and timeout fallback when a host
    // drops OOB ACKs) until all queued steps and alignments settle.
    fn deliver_xpc(&self, nav: &mut CursorNavigator, mode: FieldLineMode) {
        for _ in 0..64 {
            if self.xpc_dirty.get() {
                self.refresh_window();
                on_proxy_context_updated(self, nav, mode);
            } else if let Some(id) = nav.in_flight_id() {
                on_proxy_timeout(self, nav, mode, id);
            } else {
                break;
            }
        }
    }

    fn char_pos(&self) -> usize {
        String::from_utf16(&self.units[..self.host_pos.get()])
            .expect("valid UTF-16")
            .chars()
            .count()
    }
}

impl TextProxyCursor for MockProxy {
    fn before(&self) -> String {
        let start = self.vis_start.get();
        let pos = self.local_pos.get().clamp(start, self.vis_end.get());
        String::from_utf16(&self.units[start..pos]).expect("valid UTF-16")
    }

    fn after(&self) -> String {
        let end = self.vis_end.get();
        let pos = self.local_pos.get().clamp(self.vis_start.get(), end);
        String::from_utf16(&self.units[pos..end]).expect("valid UTF-16")
    }

    fn selection(&self) -> CursorSelection {
        CursorSelection::Caret
    }

    fn adjust(&self, offset_utf16: isize) {
        self.adjust_log.borrow_mut().push(offset_utf16);
        let cur = self.host_pos.get() as isize;
        let target = cur + offset_utf16;
        let (ignore_oob, drop_oob_ack) = match self.style {
            ProxyStyle::Full => (true, false),
            ProxyStyle::RealUiKit { ignore_oob } => (ignore_oob, false),
            ProxyStyle::UiKitNoNl {
                ignore_oob,
                drop_oob_ack,
            } => (ignore_oob, drop_oob_ack),
        };
        let oob = target < 0 || target > self.units.len() as isize;
        if oob {
            if !ignore_oob {
                let clamped = usize::try_from(target.clamp(0, self.units.len() as isize))
                    .expect("clamped target is non-negative");
                self.host_pos.set(clamped);
            }
        } else {
            self.host_pos
                .set(usize::try_from(target).expect("in-bounds target is non-negative"));
        }
        // Synchronously slice only inside the locally cached window, matching UIKit.
        let local_next = usize::try_from(
            (self.local_pos.get() as isize + offset_utf16)
                .clamp(self.vis_start.get() as isize, self.vis_end.get() as isize),
        )
        .expect("clamped local position is non-negative");
        self.local_pos.set(local_next);
        if !(oob && drop_oob_ack) {
            self.xpc_dirty.set(true);
        }
    }
}

#[test]
fn vertical_proxy_jumps_through_every_line_across_uikit_proxies() {
    let doc = "first line\n\nthird line\nfour\nfifth line";
    // Line starts: L0=0..10, L1=11..11, L2=12..22, L3=23..27, L4=28..38.
    for style in [
        ProxyStyle::Full,
        ProxyStyle::RealUiKit { ignore_oob: true },
        ProxyStyle::RealUiKit { ignore_oob: false },
        ProxyStyle::UiKitNoNl {
            ignore_oob: true,
            drop_oob_ack: false,
        },
        ProxyStyle::UiKitNoNl {
            ignore_oob: true,
            drop_oob_ack: true,
        },
    ] {
        let proxy = MockProxy::new(doc, 34, style);
        let mut nav = CursorNavigator::default();
        let mut visited_up = vec![proxy.char_pos()];
        for _ in 0..4 {
            step_vertical_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
            proxy.deliver_xpc(&mut nav, FieldLineMode::Multiline);
            visited_up.push(proxy.char_pos());
        }
        assert_eq!(
            visited_up,
            vec![34, 27, 18, 11, 6],
            "upward traversal must hit every line and keep sticky col 6"
        );

        // Overshooting at line 0 must NOT trap the cursor on line 0 when reversing down!
        step_vertical_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
        proxy.deliver_xpc(&mut nav, FieldLineMode::Multiline);

        let mut visited_down = Vec::new();
        for _ in 0..4 {
            step_vertical_proxy(&proxy, &mut nav, FieldLineMode::Multiline, 1);
            proxy.deliver_xpc(&mut nav, FieldLineMode::Multiline);
            visited_down.push(proxy.char_pos());
        }
        assert_eq!(
            visited_down,
            vec![11, 18, 27, 34],
            "downward traversal after BOF must hit every line back to L4 col 6"
        );
    }
}

#[test]
fn cursor_navigator_survives_user_repro_and_rapid_mixed_bursts() {
    // Exact user repro: "lets\ntest\nmulti\nline\nok\nok\n" (includes identical adjacent "ok" lines
    // and trailing empty line 6).
    let doc = "lets\ntest\nmulti\nline\nok\nok\n";
    let line_of = |pos: usize| doc.chars().take(pos).filter(|&c| c == '\n').count();
    for style in [
        ProxyStyle::RealUiKit { ignore_oob: true },
        ProxyStyle::RealUiKit { ignore_oob: false },
    ] {
        // Start at the trailing empty line (line 6, char 27).
        let proxy = MockProxy::new(doc, doc.chars().count(), style);
        let mut nav = CursorNavigator::default();

        // Move left onto line 5 ("ok|"), then left to "o|k", then up through EVERY line to line 0.
        step_horizontal_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
        proxy.deliver_xpc(&mut nav, FieldLineMode::Multiline);
        assert_eq!(line_of(proxy.char_pos()), 5);

        step_horizontal_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
        proxy.deliver_xpc(&mut nav, FieldLineMode::Multiline);
        assert_eq!(proxy.char_pos(), 25);

        for expected_line in (0..5).rev() {
            step_vertical_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
            proxy.deliver_xpc(&mut nav, FieldLineMode::Multiline);
            assert_eq!(line_of(proxy.char_pos()), expected_line);
        }

        // Overshoot BOF twice on line 0, then fire a rapid interleaved burst WITHOUT waiting
        // for intermediate XPC callbacks: left, left (BOF), right, right, down, down!
        let expected_after_bof = match style {
            ProxyStyle::RealUiKit { ignore_oob: false } => 0,
            _ => 1,
        };
        step_vertical_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
        proxy.deliver_xpc(&mut nav, FieldLineMode::Multiline);
        assert_eq!(proxy.char_pos(), expected_after_bof);
        step_vertical_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
        proxy.deliver_xpc(&mut nav, FieldLineMode::Multiline);
        assert_eq!(proxy.char_pos(), expected_after_bof);

        step_horizontal_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
        step_horizontal_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
        step_horizontal_proxy(&proxy, &mut nav, FieldLineMode::Multiline, 1);
        step_horizontal_proxy(&proxy, &mut nav, FieldLineMode::Multiline, 1);
        step_vertical_proxy(&proxy, &mut nav, FieldLineMode::Multiline, 1);
        step_vertical_proxy(&proxy, &mut nav, FieldLineMode::Multiline, 1);
        proxy.deliver_xpc(&mut nav, FieldLineMode::Multiline);
        assert_eq!(line_of(proxy.char_pos()), 2);
        assert_eq!(proxy.char_pos(), 12); // "mu|lti"

        // Continue down through every remaining line (including identical "ok" lines) to line 6.
        for expected_line in 3..=6 {
            step_vertical_proxy(&proxy, &mut nav, FieldLineMode::Multiline, 1);
            proxy.deliver_xpc(&mut nav, FieldLineMode::Multiline);
            assert_eq!(
                line_of(proxy.char_pos()),
                expected_line,
                "cursor got stuck leaving line {}!",
                expected_line - 1
            );
        }

        // Rapid burst of 6 ups -> back to line 0 keeping sticky col 2 ("le|ts"),
        // then horizontal right x3 stops cleanly at end of line 0 ("lets|") without
        // issuing an out-of-bounds probe past `after == ""`.
        for _ in 0..6 {
            step_vertical_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
        }
        proxy.deliver_xpc(&mut nav, FieldLineMode::Multiline);
        assert_eq!(line_of(proxy.char_pos()), 0);
        assert_eq!(proxy.char_pos(), 2);

        let before_right = proxy.adjust_log.borrow().len();
        step_horizontal_proxy(&proxy, &mut nav, FieldLineMode::Multiline, 3);
        proxy.deliver_xpc(&mut nav, FieldLineMode::Multiline);
        assert_eq!(proxy.char_pos(), 4); // "lets|" (never probes past empty `after`)
        assert_eq!(line_of(proxy.char_pos()), 0);
        assert_eq!(
            proxy.adjust_log.borrow().len(),
            before_right + 1,
            "only the in-bounds +2 adjust must be sent; never an OOB +1 probe"
        );
    }
}

#[test]
fn cursor_navigator_stops_spam_at_single_line_edges_and_respects_hints() {
    // Explicitly single-line fields (URL, search, email) never issue OOB probes.
    let single = MockProxy::new(
        "https://cranboard.app",
        21,
        ProxyStyle::RealUiKit { ignore_oob: true },
    );
    let mut nav = CursorNavigator::default();
    step_horizontal_proxy(&single, &mut nav, FieldLineMode::SingleLineHint, 1);
    step_vertical_proxy(&single, &mut nav, FieldLineMode::SingleLineHint, -1);
    step_vertical_proxy(&single, &mut nav, FieldLineMode::SingleLineHint, 1);
    assert!(single.adjust_log.borrow().is_empty());

    // Swiping right past the last word in a multiline/WKWebView field ("hello world|")
    // or left past start ("|hello") must emit ZERO OOB adjustTextPosition calls so
    // WKWebView never loses the caret, while reverse movement works immediately.
    let field = MockProxy::new(
        "hello world",
        11,
        ProxyStyle::RealUiKit { ignore_oob: true },
    );
    let mut nav = CursorNavigator::default();
    for _ in 0..10 {
        step_horizontal_proxy(&field, &mut nav, FieldLineMode::Multiline, 1);
        field.deliver_xpc(&mut nav, FieldLineMode::Multiline);
    }
    assert!(
        field.adjust_log.borrow().is_empty(),
        "must never call adjustTextPosition(+1) past EOF when after is empty"
    );
    assert_eq!(field.char_pos(), 11);

    // Moving left clears EOF latch and works immediately, and overshooting BOF emits no OOB -1.
    step_horizontal_proxy(&field, &mut nav, FieldLineMode::Multiline, -2);
    field.deliver_xpc(&mut nav, FieldLineMode::Multiline);
    assert_eq!(field.char_pos(), 9);
    step_horizontal_proxy(&field, &mut nav, FieldLineMode::Multiline, -20);
    field.deliver_xpc(&mut nav, FieldLineMode::Multiline);
    assert_eq!(field.char_pos(), 0);
    let log_at_bof = field.adjust_log.borrow().len();
    step_horizontal_proxy(&field, &mut nav, FieldLineMode::Multiline, -5);
    field.deliver_xpc(&mut nav, FieldLineMode::Multiline);
    assert_eq!(field.adjust_log.borrow().len(), log_at_bof);

    // Full-context proxies (where `after` includes `\n`) still cross newlines horizontally.
    let full = MockProxy::new("lets\ntest", 2, ProxyStyle::Full);
    let mut full_nav = CursorNavigator::default();
    step_horizontal_proxy(&full, &mut full_nav, FieldLineMode::Multiline, 3);
    full.deliver_xpc(&mut full_nav, FieldLineMode::Multiline);
    assert_eq!(full.char_pos(), 5);

    // Exact 36-char line at its end must jump UP to the previous line, not column 0 of itself.
    let line36 = "x".repeat(36);
    let before = format!("prev\n{line36}");
    assert_eq!(vertical_cursor_offset_utf16(&before, "", -1), -37);

    // Navigation reset clears sticky target column cleanly.
    let multi = MockProxy::new("abcdef\n12\n345678", 5, ProxyStyle::Full);
    nav.reset_session();
    step_vertical_proxy(&multi, &mut nav, FieldLineMode::Multiline, 1);
    multi.deliver_xpc(&mut nav, FieldLineMode::Multiline);
    assert_eq!(multi.char_pos(), 9); // end of "12"
    nav.reset_navigation();
    step_vertical_proxy(&multi, &mut nav, FieldLineMode::Multiline, 1);
    multi.deliver_xpc(&mut nav, FieldLineMode::Multiline);
    assert_eq!(multi.char_pos(), 12); // col 2 ("34|5678") after reset
}

#[test]
fn horizontal_swipe_before_first_letter_never_overshoots_on_timeout_or_up_drift() {
    // Repro: cursor is 2 chars in ("he|llo world"), user swipes left rapidly past the
    // first letter while the host suppresses/delays `textDidChange:` at BOF.
    let proxy = MockProxy::new("hello world", 2, ProxyStyle::RealUiKit { ignore_oob: true });
    let mut nav = CursorNavigator::default();

    let flight = step_horizontal_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
    // Queue rapid follow-up left steps before `textDidChange:` arrives.
    step_horizontal_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
    step_horizontal_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
    step_horizontal_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
    // Simulate host suppressing `textDidChange:` so the XPC timeout fires:
    // stale queued burst steps MUST NOT replay against pre-move "he".
    let id = flight.expect("first step in flight");
    on_proxy_timeout(&proxy, &mut nav, FieldLineMode::Multiline, id);
    assert_eq!(proxy.char_pos(), 1);
    assert_eq!(proxy.adjust_log.borrow().as_slice(), &[-1]);

    // Reach index 0 cleanly, then attempt both horizontal left and accidental up-drift.
    proxy.refresh_window();
    step_horizontal_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -5);
    proxy.deliver_xpc(&mut nav, FieldLineMode::Multiline);
    assert_eq!(proxy.char_pos(), 0);
    let log_at_zero = proxy.adjust_log.borrow().len();

    step_horizontal_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -3);
    step_vertical_proxy(&proxy, &mut nav, FieldLineMode::Multiline, -1);
    proxy.deliver_xpc(&mut nav, FieldLineMode::Multiline);
    assert_eq!(proxy.char_pos(), 0);
    assert_eq!(
        proxy.adjust_log.borrow().len(),
        log_at_zero,
        "must never send any adjust before the first letter (BOF)"
    );
}
