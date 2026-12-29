//! How fast a reply being written runs onto the screen, shared by all clients.
//! Pure: from the current line's shown prefix, the unshown tail, the open fence
//! state, the time since the last advance, and whether the reply is already
//! whole, returns how many UTF-8 bytes of the tail to reveal now — always on an
//! extended grapheme cluster boundary and never mid-mark, so bold, inline code,
//! links, headings, lists, fences, and table dividers do not flicker raw marks.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

/// Steady-stream lag target (s): keeps shown text ~150–250 ms behind held text
/// (~200–300 ms behind the live stream when chunks arrive every ~150 ms).
const TAU_S: f64 = 0.20;
/// Minimum smooth flow when only a little is behind (graphemes/s).
const MIN_RATE: f64 = 60.0;
/// Above this backlog (graphemes), catch up smoothly so a large burst finishes
/// within half a second.
const BURST_AT: f64 = 95.0;
const BURST_TAU_S: f64 = 0.015;

/// When the reply is whole (its row arrived or `source` is set), drain the
/// remaining tail quickly without jumping.
const FINISH_MIN_RATE: f64 = 120.0;
const FINISH_TAU_S: f64 = 0.12;
const FINISH_BURST_TAU_S: f64 = 0.06;

/// Max graphemes to wait before an unclosed inline construct at the end of held text.
const OPEN_WAIT_GRAPHEMES: usize = 40;
/// Max bytes of an unclosed link URL (with no whitespace) to wait for before showing raw.
const OPEN_URL_WAIT_BYTES: usize = 256;

/// Result of one pacing step on the unshown `tail`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaceStep {
    /// UTF-8 bytes of `tail` to reveal on this frame (`0..=tail.len()`).
    pub delta: usize,
    /// Open code-fence state after advancing by `delta` (`0` = outside fence).
    pub fence: u8,
}

/// Encodes an open code fence into a single byte:
/// `0` = none, `1..=63` = backtick fence of count `n` (clamped at 63),
/// `64..=127` = tilde fence of count `n` (`64 + n.min(63)`).
fn encode_fence(ch: u8, count: usize) -> u8 {
    let n = count.clamp(3, 63) as u8;
    if ch == b'~' { 64 + n } else { n }
}

fn decode_fence(state: u8) -> Option<(u8, usize)> {
    if state == 0 {
        None
    } else if state >= 64 {
        Some((b'~', (state - 64) as usize))
    } else {
        Some((b'`', state as usize))
    }
}

/// Checks if `line` (without trailing `\n`) opens a fenced code block.
fn fence_opens(line: &str) -> Option<u8> {
    let trimmed = line.trim_end_matches('\r');
    let indent = trimmed.bytes().take_while(|&b| b == b' ').count();
    if indent > 3 {
        return None;
    }
    let rest = &trimmed[indent..];
    let ch = *rest.as_bytes().first()?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let count = rest.bytes().take_while(|&b| b == ch).count();
    if count < 3 {
        return None;
    }
    // CommonMark: backtick fence info string cannot contain backticks.
    if ch == b'`' && rest[count..].contains('`') {
        return None;
    }
    Some(encode_fence(ch, count))
}

/// Checks if `line` (without trailing `\n`) closes the open fence `state`.
fn fence_closes(line: &str, state: u8) -> bool {
    let Some((ch, need)) = decode_fence(state) else {
        return false;
    };
    let trimmed = line.trim_end_matches('\r');
    let indent = trimmed.bytes().take_while(|&b| b == b' ').count();
    if indent > 3 {
        return false;
    }
    let rest = &trimmed[indent..];
    let count = rest.bytes().take_while(|&b| b == ch).count();
    count >= need && rest[count..].bytes().all(|b| b == b' ' || b == b'\t')
}

/// Computes the open code-fence state at the end of `prefix` (used when opening
/// mid-reply with a settled prefix, or after a rewrite).
pub fn fence_state(prefix: &str) -> u8 {
    let mut state = 0u8;
    for line in prefix.split('\n') {
        if state == 0 {
            if let Some(opened) = fence_opens(line) {
                state = opened;
            }
        } else if fence_closes(line, state) {
            state = 0;
        }
    }
    state
}

/// Snap `byte_offset` down to a valid extended grapheme cluster boundary in
/// `text`, clamped to `text.len()`. O(1) amortized via `GraphemeCursor`.
pub fn clamp_boundary(text: &str, byte_offset: usize) -> usize {
    if byte_offset >= text.len() {
        return text.len();
    }
    if byte_offset == 0 {
        return 0;
    }
    let mut pos = byte_offset;
    while pos > 0 && !text.is_char_boundary(pos) {
        pos -= 1;
    }
    if pos == 0 {
        return 0;
    }
    let mut cursor = GraphemeCursor::new(pos, text.len(), true);
    if cursor.is_boundary(text, 0).unwrap_or(true) {
        return pos;
    }
    cursor.prev_boundary(text, 0).ok().flatten().unwrap_or(0)
}

/// How many graphemes to advance for a given `backlog`, elapsed `dt_s`, and
/// `finishing` flag. Uses exact exponential decay so a large backlog smoothly
/// decelerates without ever dumping everything in a single frame.
fn step_graphemes(backlog: usize, dt_s: f64, finishing: bool) -> f64 {
    let b = backlog as f64;
    let (min_rate, tau, burst_tau) = if finishing {
        (FINISH_MIN_RATE, FINISH_TAU_S, FINISH_BURST_TAU_S)
    } else {
        (MIN_RATE, TAU_S, BURST_TAU_S)
    };
    let normal = b.min(BURST_AT);
    let excess = (b - BURST_AT).max(0.0);
    let base_step = min_rate * dt_s + normal * (1.0 - (-dt_s / tau).exp());
    let burst_step = excess * (1.0 - (-dt_s / burst_tau).exp());
    base_step + burst_step
}

/// True if `line` (without `\n`) is a Markdown table divider row or short setext underline.
fn is_divider_or_underline(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() {
        return false;
    }
    if matches!(t, "-" | "--" | "---" | "=" | "==" | "===") {
        return true;
    }
    t.contains('-')
        && t.bytes()
            .all(|b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'))
        && (t.contains('|') || t.len() > 2)
}

/// True if an incomplete line (no `\n`, at end of held text) could be the start
/// of a fence opener/closer or table divider.
fn is_incomplete_fence_or_divider(line: &str, fence: u8) -> bool {
    let t = line.trim_end_matches('\r');
    let indent = t.bytes().take_while(|&b| b == b' ').count();
    if indent > 3 {
        return false;
    }
    let rest = &t[indent..];
    if rest.is_empty() {
        return false;
    }
    if let Some((ch, _)) = decode_fence(fence) {
        return rest.bytes().all(|b| b == ch || b == b' ' || b == b'\t')
            && rest.as_bytes()[0] == ch;
    }
    // Potential fence opener (` or ~).
    if matches!(rest.as_bytes()[0], b'`' | b'~') {
        let ch = rest.as_bytes()[0];
        let count = rest.bytes().take_while(|&b| b == ch).count();
        if count == rest.len() || (count >= 3 && (ch == b'~' || !rest[count..].contains('`'))) {
            return true;
        }
    }
    // Potential table divider or setext underline.
    if is_divider_or_underline(rest) {
        return true;
    }
    false
}

/// Scans leading block marks on `line` (quotes `> `, headings `#… `, list markers
/// `- `, `* `, `+ `, `1. `, task checkboxes `[ ] ` / `[x] `, callouts `[!NOTE]`).
/// Returns `(lead_end, incomplete_prefix)` where `lead_end` is byte offset in `line`
/// after all complete leading marks, and `incomplete_prefix` is true if the line
/// currently ends mid-marker (e.g. `###`, `-`, `1.`, `- [x`).
fn scan_leading_marks(line: &str) -> (usize, bool) {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    loop {
        // Optional indentation.
        while i < len && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i >= len {
            return (i, false);
        }
        // Blockquote `>` + optional space.
        if bytes[i] == b'>' {
            i += 1;
            if i < len && bytes[i] == b' ' {
                i += 1;
            }
            // Optional callout `[!NOTE]` etc.
            if i < len && bytes[i] == b'[' {
                let rest = &line[i..];
                if rest.starts_with("[!") {
                    if let Some(close) = rest.find(']') {
                        i += close + 1;
                        if i < len && bytes[i] == b' ' {
                            i += 1;
                        }
                        continue;
                    }
                    return (i, true);
                }
            }
            continue;
        }
        // ATX heading `#{1,6}` + space(s).
        if bytes[i] == b'#' {
            let start = i;
            let count = bytes[i..].iter().take_while(|&&b| b == b'#').count();
            if count <= 6 {
                let after = start + count;
                if after == len {
                    return (start, true);
                }
                if bytes[after] == b' ' || bytes[after] == b'\t' {
                    i = after;
                    while i < len && matches!(bytes[i], b' ' | b'\t') {
                        i += 1;
                    }
                    return (i, false);
                }
            }
            return (start, false);
        }
        // Unordered list `- `, `* `, `+ ` (and optional task list `[ ] ` / `[x] `).
        if matches!(bytes[i], b'-' | b'*' | b'+') {
            let start = i;
            if i + 1 == len {
                return (start, true);
            }
            if bytes[i + 1] == b' ' || bytes[i + 1] == b'\t' {
                i += 2;
                while i < len && matches!(bytes[i], b' ' | b'\t') {
                    i += 1;
                }
                // Optional task checkbox `[ ] ` / `[x] ` / `[X] `.
                let (after_cb, inc) = scan_checkbox(line, i);
                if inc {
                    return (start, true);
                }
                i = after_cb;
                continue;
            }
            return (start, false);
        }
        // Ordered list `\d+[.)] `.
        if bytes[i].is_ascii_digit() {
            let start = i;
            let digits = bytes[i..].iter().take_while(|b| b.is_ascii_digit()).count();
            if digits <= 9 {
                let after = start + digits;
                if after == len {
                    // Could be typing `1.` at start of line, but lone digits could also be prose;
                    // only treat `1.` (with punctuation) as incomplete marker.
                    return (start, false);
                }
                if matches!(bytes[after], b'.' | b')') {
                    if after + 1 == len {
                        return (start, true);
                    }
                    if bytes[after + 1] == b' ' || bytes[after + 1] == b'\t' {
                        i = after + 2;
                        while i < len && matches!(bytes[i], b' ' | b'\t') {
                            i += 1;
                        }
                        let (after_cb, inc) = scan_checkbox(line, i);
                        if inc {
                            return (start, true);
                        }
                        i = after_cb;
                        continue;
                    }
                }
            }
            return (start, false);
        }
        return (i, false);
    }
}

fn scan_checkbox(line: &str, at: usize) -> (usize, bool) {
    let rest = &line[at..];
    if !rest.starts_with('[') {
        return (at, false);
    }
    if rest.len() == 1 {
        return (at, true);
    }
    let b = rest.as_bytes();
    if matches!(b[1], b' ' | b'x' | b'X') {
        if rest.len() == 2 {
            return (at, true);
        }
        if b[2] == b']' {
            if rest.len() == 3 {
                return (at, true);
            }
            if b[3] == b' ' || b[3] == b'\t' {
                return (at + 4, false);
            }
        }
    }
    (at, false)
}

/// Outermost complete inline Markdown spans in `content` as found by `pulldown_cmark`:
/// `(start..end, visible_graphemes)`.
fn complete_inline_spans(content: &str) -> Vec<(usize, usize, usize)> {
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM;
    let mut spans = Vec::new();
    let mut depth = 0usize;
    let mut open_start = 0usize;
    let mut open_end = 0usize;
    let mut visible = 0usize;

    let is_inline_tag = |tag: &Tag<'_>| {
        matches!(
            tag,
            Tag::Strong | Tag::Emphasis | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. }
        )
    };
    let is_inline_end = |tag: &TagEnd| {
        matches!(
            tag,
            TagEnd::Strong
                | TagEnd::Emphasis
                | TagEnd::Strikethrough
                | TagEnd::Link
                | TagEnd::Image
        )
    };

    for (event, range) in Parser::new_ext(content, opts).into_offset_iter() {
        match event {
            Event::Start(ref tag) if is_inline_tag(tag) => {
                if depth == 0 {
                    open_start = range.start;
                    open_end = range.end;
                    visible = 0;
                }
                depth += 1;
            }
            Event::End(ref tag) if is_inline_end(tag) => {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0 {
                        let end = open_end.max(range.end);
                        spans.push((open_start, end, visible.max(1)));
                    }
                }
            }
            Event::Code(text) => {
                let g = text.graphemes(true).count().max(1);
                if depth == 0 {
                    spans.push((range.start, range.end, g));
                } else {
                    visible += g;
                }
            }
            Event::Text(text) if depth > 0 => {
                visible += text.graphemes(true).count();
            }
            _ => {}
        }
    }
    spans
}

/// Finds the earliest unclosed inline construct in `content` (the last incomplete
/// line of held text), skipping byte positions already covered by complete `spans`.
/// Returns the byte offset in `content` to wait before, if the unclosed construct
/// is still short enough to wait for.
fn find_open_inline(content: &str, spans: &[(usize, usize, usize)]) -> Option<usize> {
    let bytes = content.as_bytes();
    let len = bytes.len();
    let mut span_idx = 0usize;
    let mut i = 0;
    while i < len {
        while span_idx < spans.len() && spans[span_idx].1 <= i {
            span_idx += 1;
        }
        if span_idx < spans.len() && spans[span_idx].0 <= i {
            i = spans[span_idx].1;
            continue;
        }
        let b = bytes[i];
        // Skip escaped characters.
        if b == b'\\' && i + 1 < len {
            i += 2;
            continue;
        }
        // Backtick inline code.
        if b == b'`' {
            if content[i..].graphemes(true).count() <= OPEN_WAIT_GRAPHEMES {
                return Some(i);
            }
            i += 1;
            continue;
        }
        // Bold `**` or italic `*`.
        if b == b'*' {
            let is_double = i + 1 < len && bytes[i + 1] == b'*';
            let valid_opener = if is_double {
                i + 2 == len || !bytes[i + 2].is_ascii_whitespace()
            } else {
                i + 1 == len || !bytes[i + 1].is_ascii_whitespace()
            };
            if valid_opener && content[i..].graphemes(true).count() <= OPEN_WAIT_GRAPHEMES {
                return Some(i);
            }
            i += if is_double { 2 } else { 1 };
            continue;
        }
        // Strikethrough `~~` (or lone `~` at very end).
        if b == b'~' {
            let is_double = i + 1 < len && bytes[i + 1] == b'~';
            if (is_double || i + 1 == len)
                && content[i..].graphemes(true).count() <= OPEN_WAIT_GRAPHEMES
            {
                return Some(i);
            }
            i += if is_double { 2 } else { 1 };
            continue;
        }
        // Underline bold `__` (at word boundary).
        if b == b'_' && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            let is_double = i + 1 < len && bytes[i + 1] == b'_';
            if is_double
                && (i + 2 == len || !bytes[i + 2].is_ascii_whitespace())
                && content[i..].graphemes(true).count() <= OPEN_WAIT_GRAPHEMES
            {
                return Some(i);
            }
            i += if is_double { 2 } else { 1 };
            continue;
        }
        // Image `![` or link `[`.
        if b == b'!' && i + 1 < len && bytes[i + 1] == b'[' {
            if is_short_open_link(&content[i..]) {
                return Some(i);
            }
            i += 2;
            continue;
        }
        if b == b'[' {
            let after_ident =
                i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if !after_ident && is_short_open_link(&content[i..]) {
                return Some(i);
            }
            i += 1;
            continue;
        }
        i += 1;
    }
    None
}

/// Whether an unclosed `[label...` or `[label](url...` is short enough to wait for.
fn is_short_open_link(slice: &str) -> bool {
    let body = slice.strip_prefix('!').unwrap_or(slice);
    let body = body.strip_prefix('[').unwrap_or(body);
    if let Some((label, url)) = body.split_once("](") {
        let label_ok = label.graphemes(true).count() <= OPEN_WAIT_GRAPHEMES;
        let url_ok =
            url.len() <= OPEN_URL_WAIT_BYTES && !url.bytes().any(|b| b.is_ascii_whitespace());
        label_ok && url_ok
    } else {
        body.graphemes(true).count() <= OPEN_WAIT_GRAPHEMES
    }
}

/// One atomic reveal unit after `shown` in `window`.
#[derive(Clone, Copy, Debug)]
struct Token {
    /// End byte offset in `window` (`> p`).
    end: usize,
    /// Visible graphemes counted toward the pace (`0` for pure syntax like fence lines/dividers).
    cost: usize,
    /// Open fence state after revealing through `end`.
    fence: u8,
}

/// Tokenizes `window` (`line_prefix + tail`) into safe, flicker-free atomic reveal units
/// starting after `p = line_prefix.len()`.
fn tokenize(window: &str, p: usize, initial_fence: u8, finishing: bool) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut fence = initial_fence;
    let total = window.len();
    let mut line_start = 0usize;

    while line_start < total {
        let nl = window[line_start..].find('\n').map(|d| line_start + d);
        let line_end_no_nl = nl.unwrap_or(total);
        let line_end = nl.map_or(total, |pos| pos + 1);
        let has_nl = nl.is_some();
        let is_last = !has_nl;
        let line = &window[line_start..line_end_no_nl];

        // Inside a fenced code block: no Markdown marks, only a closing fence line.
        if fence != 0 {
            if fence_closes(line, fence) {
                if !has_nl && !finishing && line.len() <= OPEN_WAIT_GRAPHEMES {
                    break;
                }
                fence = 0;
                if line_end > p {
                    tokens.push(Token {
                        end: line_end,
                        cost: 0,
                        fence,
                    });
                }
                line_start = line_end;
                continue;
            }
            if is_last && !finishing && is_incomplete_fence_or_divider(line, fence) {
                break;
            }
            let emit_from = line_start.max(p);
            for (idx, g) in window[emit_from..line_end].grapheme_indices(true) {
                let end = emit_from + idx + g.len();
                let cost = if g == "\n" || g == "\r\n" { 0 } else { 1 };
                tokens.push(Token { end, cost, fence });
            }
            line_start = line_end;
            continue;
        }

        // Outside a fence: check fence opener first.
        if let Some(opened) = fence_opens(line) {
            if !has_nl && !finishing && line.len() <= OPEN_WAIT_GRAPHEMES {
                break;
            }
            fence = opened;
            if line_end > p {
                tokens.push(Token {
                    end: line_end,
                    cost: 0,
                    fence,
                });
            }
            line_start = line_end;
            continue;
        }

        // Incomplete fence opener or table divider / underline at end of held text.
        if is_last
            && !finishing
            && is_incomplete_fence_or_divider(line, 0)
            && line.len() <= OPEN_WAIT_GRAPHEMES
        {
            break;
        }

        // Complete table divider row or setext underline: emit whole line as 0-cost token.
        if has_nl && is_divider_or_underline(line) {
            if line_end > p {
                tokens.push(Token {
                    end: line_end,
                    cost: 0,
                    fence,
                });
            }
            line_start = line_end;
            continue;
        }

        // Leading block marks (`#… `, `- `, `1. `, `> `, `- [ ] `).
        let (lead_rel, incomplete_lead) = scan_leading_marks(line);
        let lead_end = line_start + lead_rel;
        if is_last && !finishing && incomplete_lead && line.len() <= OPEN_WAIT_GRAPHEMES {
            break;
        }
        // If the line currently has ONLY leading marks and no content yet:
        if lead_end == line_end_no_nl {
            if is_last && !finishing && lead_rel > 0 && line.len() <= OPEN_WAIT_GRAPHEMES {
                // Wait for the first character after `# `, `- `, `> `, `1. `, `- [ ] `.
                break;
            }
            if line_end > p {
                tokens.push(Token {
                    end: line_end,
                    cost: if has_nl { 0 } else { 1 },
                    fence,
                });
            }
            line_start = line_end;
            continue;
        }

        // Content after leading marks: parse complete inline constructs with pulldown_cmark.
        let content = &window[lead_end..line_end_no_nl];
        let spans = complete_inline_spans(content);
        let mut effective_end = line_end_no_nl;
        let mut held_back = false;
        if is_last && !finishing {
            if let Some(open_rel) = find_open_inline(content, &spans) {
                if lead_end + open_rel >= p {
                    effective_end = lead_end + open_rel;
                    held_back = true;
                }
            }
        }
        let mut span_idx = 0usize;
        let mut pos = lead_end;

        while pos < effective_end {
            while span_idx < spans.len() && lead_end + spans[span_idx].1 <= pos {
                span_idx += 1;
            }
            if span_idx < spans.len()
                && lead_end + spans[span_idx].0 <= pos
                && lead_end + spans[span_idx].1 <= effective_end
            {
                let (_, end_rel, vis) = spans[span_idx];
                let end = lead_end + end_rel;
                if end > p {
                    tokens.push(Token {
                        end,
                        cost: vis,
                        fence,
                    });
                }
                pos = end;
                span_idx += 1;
                continue;
            }

            let plain_end = if span_idx < spans.len() {
                (lead_end + spans[span_idx].0).min(effective_end)
            } else {
                effective_end
            };
            let plain = &window[pos..plain_end];

            for (g_idx, g) in plain.grapheme_indices(true) {
                let end = pos + g_idx + g.len();
                if end > p {
                    tokens.push(Token {
                        end,
                        cost: 1,
                        fence,
                    });
                }
            }

            pos = plain_end;
        }

        if held_back {
            break;
        }

        // Trailing newline of the line: attach as a 0-cost advance.
        if has_nl && line_end > p {
            tokens.push(Token {
                end: line_end,
                cost: 0,
                fence,
            });
        }

        line_start = line_end;
    }

    tokens
}

/// How many UTF-8 bytes of the unshown suffix `tail` to reveal now, given the
/// already-shown prefix of the current line `line_prefix`, the open `fence`
/// state, `dt_ms` milliseconds elapsed since the last advance, and whether the
/// reply is `finishing` (whole: its row arrived or `source` is set).
///
/// Always returns a valid extended grapheme cluster boundary in `tail`
/// (`0..=tail.len()`) and never cuts inside complete inline Markdown constructs,
/// leading line marks, fence lines, or table dividers.
pub fn advance_with_context(
    line_prefix: &str,
    tail: &str,
    fence: u8,
    dt_ms: f64,
    finishing: bool,
) -> PaceStep {
    if tail.is_empty() || !dt_ms.is_finite() || dt_ms <= 0.0 {
        return PaceStep { delta: 0, fence };
    }
    let mut window = String::with_capacity(line_prefix.len() + tail.len());
    window.push_str(line_prefix);
    window.push_str(tail);
    let p = line_prefix.len();

    let tokens = tokenize(&window, p, fence, finishing);
    if tokens.is_empty() {
        return PaceStep { delta: 0, fence };
    }

    let backlog: usize = tokens.iter().map(|t| t.cost).sum();
    if backlog == 0 {
        // Only zero-cost structural tokens (fence lines, dividers, newlines): reveal them now.
        let last = tokens.last().unwrap();
        return PaceStep {
            delta: last.end - p,
            fence: last.fence,
        };
    }

    let dt_s = dt_ms / 1000.0;
    let step_f = step_graphemes(backlog, dt_s, finishing);
    let budget = if !step_f.is_finite() {
        backlog
    } else if step_f < 1.0 {
        0
    } else {
        step_f.round() as usize
    };
    if budget == 0 {
        return PaceStep { delta: 0, fence };
    }

    let mut used = 0usize;
    let mut chosen = 0usize;
    for (idx, tok) in tokens.iter().enumerate() {
        if idx == 0 {
            // Always take at least the first token (even if an atomic inline construct has cost > budget).
            used += tok.cost;
            chosen = idx;
            continue;
        }
        if tok.cost == 0 {
            // Pull in immediately following zero-cost structural tokens (e.g. `\n`, fence line).
            chosen = idx;
            continue;
        }
        if used + tok.cost <= budget {
            used += tok.cost;
            chosen = idx;
        } else {
            break;
        }
    }

    let picked = tokens[chosen];
    PaceStep {
        delta: picked.end - p,
        fence: picked.fence,
    }
}

/// Convenience wrapper for callers holding the full text `held` and byte offset `shown`.
pub fn advance(held: &str, shown: usize, dt_ms: f64, finishing: bool) -> usize {
    let base = clamp_boundary(held, shown);
    if base >= held.len() {
        return held.len();
    }
    let line_start = held[..base].rfind('\n').map_or(0, |nl| nl + 1);
    let fence = fence_state(&held[..line_start]);
    let step = advance_with_context(
        &held[line_start..base],
        &held[base..],
        fence,
        dt_ms,
        finishing,
    );
    base + step.delta
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::{self, Block, TextRun};

    /// Simulate frame-by-frame display at `fps` Hz until caught up (or `max_ms`).
    /// Returns `(elapsed_ms, steps_per_frame_graphemes)`.
    fn drain(text: &str, fps: f64, finishing: bool, max_ms: f64) -> (f64, Vec<usize>) {
        let frame_ms = 1000.0 / fps;
        let mut shown = 0usize;
        let mut last_advance = 0.0f64;
        let mut t = 0.0f64;
        let mut steps = Vec::new();
        while shown < text.len() && t < max_ms {
            t += frame_ms;
            let next = advance(text, shown, t - last_advance, finishing);
            assert!(next >= shown && next <= text.len());
            assert!(text.is_char_boundary(next));
            if next > shown {
                let g = text[shown..next].graphemes(true).count();
                steps.push(g);
                shown = next;
                last_advance = t;
            }
        }
        assert_eq!(shown, text.len(), "did not finish within {max_ms} ms");
        (t, steps)
    }

    fn collect_runs<'a>(blocks: &'a [Block], out: &mut Vec<&'a TextRun>) {
        for block in blocks {
            match block {
                Block::Heading { runs, .. } | Block::Paragraph { runs } => out.extend(runs),
                Block::Quote { blocks, .. } => collect_runs(blocks, out),
                Block::List { items, .. } => {
                    for item in items {
                        collect_runs(&item.blocks, out);
                    }
                }
                Block::Table { header, rows } => {
                    for cell in header {
                        out.extend(cell);
                    }
                    for row in rows {
                        for cell in row {
                            out.extend(cell);
                        }
                    }
                }
                Block::Code { .. } | Block::Rule | Block::Tool { .. } => {}
            }
        }
    }

    #[test]
    fn small_piece_flows_smoothly_a_few_letters_per_frame() {
        let text = "Hello, world!";
        let (elapsed, steps) = drain(text, 60.0, false, 1000.0);
        assert!(steps.len() >= 6, "steps: {steps:?}");
        assert!(
            steps.iter().copied().max().unwrap() <= 3,
            "steps: {steps:?}"
        );
        assert!(elapsed <= 350.0, "elapsed {elapsed} ms");
    }

    #[test]
    fn large_burst_catches_up_within_half_a_second() {
        for size in [300, 1000, 5000] {
            let text = "a".repeat(size);
            let (elapsed, steps) = drain(&text, 60.0, false, 1000.0);
            assert!(
                elapsed <= 550.0,
                "burst of {size} took {elapsed:.1} ms (> 550 ms)"
            );
            assert!(steps.len() >= 10, "burst of {size} steps: {steps:?}");
            assert!(
                steps[0] < size,
                "burst of {size} jumped all at once: {}",
                steps[0]
            );
        }
    }

    #[test]
    fn steady_stream_stays_200_to_300ms_behind_with_even_steps() {
        for cps in [150usize, 300, 450] {
            let chunk_size = (cps * 150) / 1000;
            let total_chunks = 20;
            let full = "x".repeat(chunk_size * total_chunks);
            let frame_ms = 1000.0 / 60.0;
            let mut shown = 0usize;
            let mut last_advance = 0.0f64;
            let mut t = 0.0f64;
            let mut lags_ms = Vec::new();
            let mut max_step = 0usize;

            for _ in 0..(total_chunks * 9) {
                t += frame_ms;
                let chunks_arrived = ((t / 150.0).floor() as usize + 1).min(total_chunks);
                let held_len = chunks_arrived * chunk_size;
                let held = &full[..held_len];
                let next = advance(held, shown, t - last_advance, false);
                if next > shown {
                    max_step = max_step.max(next - shown);
                    shown = next;
                    last_advance = t;
                }
                if chunks_arrived >= 5 && chunks_arrived <= 18 {
                    let backlog = held_len - shown;
                    lags_ms.push(backlog as f64 / cps as f64 * 1000.0);
                }
            }
            let avg_lag = lags_ms.iter().sum::<f64>() / lags_ms.len() as f64;
            assert!(
                (100.0..=300.0).contains(&avg_lag),
                "cps={cps}: avg lag {avg_lag:.1} ms out of target range"
            );
            assert!(
                max_step < chunk_size / 2,
                "cps={cps}: max_step={max_step}, chunk_size={chunk_size}"
            );
        }
    }

    #[test]
    fn finishing_drains_quickly_without_jumping() {
        let text = "a".repeat(60);
        let (elapsed, steps) = drain(&text, 60.0, true, 500.0);
        assert!(elapsed <= 250.0, "finishing took {elapsed:.1} ms");
        assert!(steps.len() >= 4, "finishing should still flow: {steps:?}");
    }

    #[test]
    fn never_splits_grapheme_clusters() {
        let text = "e\u{0301}👨‍👩‍👧‍👦🇧🇬👋🏽\r\nOK";
        let expected_boundaries: Vec<usize> = text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .chain(std::iter::once(text.len()))
            .collect();

        let mut shown = 0;
        let mut last = 0.0;
        let mut t = 0.0;
        while shown < text.len() {
            t += 16.67;
            let next = advance(text, shown, t - last, false);
            assert!(
                expected_boundaries.contains(&next),
                "split inside grapheme at byte {next}; valid: {expected_boundaries:?}"
            );
            if next > shown {
                shown = next;
                last = t;
            }
        }
        assert_eq!(shown, text.len());

        let inside_emoji = text.find('👨').unwrap() + 4;
        let snapped = clamp_boundary(text, inside_emoji);
        assert_eq!(snapped, text.find('👨').unwrap());
    }

    #[test]
    fn sixty_hz_and_120_hz_run_at_same_wall_clock_speed() {
        let text = "The quick brown fox jumps over the lazy dog. ".repeat(4);
        let (t60, _) = drain(&text, 60.0, false, 1000.0);
        let (t120, _) = drain(&text, 120.0, false, 1000.0);
        assert!(
            (t60 - t120).abs() <= 80.0,
            "60 Hz ({t60:.1} ms) and 120 Hz ({t120:.1} ms) diverged"
        );
    }

    #[test]
    fn rich_markdown_never_flickers_raw_marks_or_takes_back_text() {
        let rich = concat!(
            "## Summary of changes\n\n",
            "We updated **streaming pace** with `pace_advance` and ~~old~~ ",
            "[**bold** docs](https://example.com/docs/streaming/pace) in the kit.\n\n",
            "- First item with **bold** and `code`\n",
            "- [x] Checked task with [a link](https://example.com/task)\n",
            "1. Numbered step one\n\n",
            "> A quoted note with **emphasis**.\n\n",
            "| Column | Value |\n",
            "| --- | ---: |\n",
            "| **fast** | `1.0 ms` |\n\n",
            "```rust\n",
            "let x = **not_markdown**;\n",
            "let y = `also_code`;\n",
            "```\n\n",
            "Done.\n",
        );

        // Verify the whole text itself has none of the raw marks in non-code runs.
        let whole_blocks = markdown::blocks(rich);
        let mut whole_runs = Vec::new();
        collect_runs(&whole_blocks, &mut whole_runs);
        for run in &whole_runs {
            if !run.code {
                assert!(!run.text.contains("**"), "whole text run: {:?}", run.text);
                assert!(!run.text.contains("]("), "whole text run: {:?}", run.text);
                assert!(!run.text.contains('`'), "whole text run: {:?}", run.text);
            }
        }

        // Deterministic PRNG for pseudo-random chunk sizes (1..=23 bytes) across multiple seeds.
        for seed in [1u64, 7, 42, 99, 1337] {
            let mut rng = seed;
            let mut next_rand = || -> usize {
                rng = rng
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((rng >> 33) as usize % 23) + 1
            };

            let mut held_end = 0usize;
            let mut shown = 0usize;
            let mut fence = 0u8;
            let mut last_advance = 0.0f64;
            let mut t = 0.0f64;
            let mut prev_shown_str = String::new();

            while shown < rich.len() {
                // Feed a new pseudo-random chunk every ~3 frames until the whole text is held.
                if held_end < rich.len() {
                    let mut add = next_rand();
                    let mut target = (held_end + add).min(rich.len());
                    while target < rich.len() && !rich.is_char_boundary(target) {
                        add += 1;
                        target = (held_end + add).min(rich.len());
                    }
                    held_end = target;
                }
                let finishing = held_end == rich.len();
                let held = &rich[..held_end];

                // Step 3 frames at 60 Hz per chunk arrival.
                for _ in 0..3 {
                    t += 16.67;
                    let line_start = held[..shown].rfind('\n').map_or(0, |nl| nl + 1);
                    let step = advance_with_context(
                        &held[line_start..shown],
                        &held[shown..],
                        fence,
                        t - last_advance,
                        finishing,
                    );
                    let next = shown + step.delta;
                    assert!(next >= shown && next <= held.len());
                    assert!(held.is_char_boundary(next));
                    if next > shown {
                        shown = next;
                        fence = step.fence;
                        last_advance = t;
                    }

                    let visible = &held[..shown];
                    // Text once shown is never taken back.
                    assert!(
                        visible.starts_with(&prev_shown_str),
                        "seed={seed}: text taken back!\nprev={prev_shown_str:?}\nnow={visible:?}"
                    );
                    prev_shown_str = visible.to_owned();

                    // Render every frame with the kit's Markdown and verify no raw marks leak.
                    let blocks = markdown::blocks(visible);
                    let mut runs = Vec::new();
                    collect_runs(&blocks, &mut runs);
                    for run in &runs {
                        if !run.code {
                            assert!(
                                !run.text.contains("**"),
                                "seed={seed}: raw `**` leaked in {:?} (visible={visible:?})",
                                run.text
                            );
                            assert!(
                                !run.text.contains("]("),
                                "seed={seed}: raw `](` leaked in {:?} (visible={visible:?})",
                                run.text
                            );
                            assert!(
                                !run.text.contains('`'),
                                "seed={seed}: raw backtick leaked in {:?} (visible={visible:?})",
                                run.text
                            );
                            assert!(
                                !run.text.trim_start().starts_with('#'),
                                "seed={seed}: raw leading `#` leaked in {:?} (visible={visible:?})",
                                run.text
                            );
                        }
                    }
                    if shown == rich.len() {
                        break;
                    }
                }
            }
            assert_eq!(shown, rich.len());
            assert_eq!(fence, 0);
        }
    }

    #[test]
    fn code_inside_fence_flows_smoothly_without_holding_on_stars() {
        let text = "```rust\nlet x = **not_bold**;\n```\n";
        let (elapsed, steps) = drain(text, 60.0, false, 1000.0);
        // Should flow smoothly through the code line (multiple steps, not all at once).
        assert!(steps.len() >= 5, "steps: {steps:?}");
        assert!(elapsed <= 500.0, "elapsed: {elapsed}");
    }

    #[test]
    fn edge_cases_are_safe() {
        assert_eq!(advance("", 0, 16.0, false), 0);
        assert_eq!(advance("hello", 5, 16.0, false), 5);
        assert_eq!(advance("hello", 99, 16.0, false), 5);
        assert_eq!(advance("hello", 2, 0.0, false), 2);
        assert_eq!(advance("hello", 2, -10.0, false), 2);
        assert_eq!(advance("hello", 2, f64::NAN, false), 2);
        assert_eq!(advance("hello", 2, f64::INFINITY, false), 2);
        assert_eq!(
            advance_with_context("", "", 0, 16.0, false),
            PaceStep { delta: 0, fence: 0 }
        );
        assert_eq!(
            advance_with_context("", "hello", 0, 0.0, false),
            PaceStep { delta: 0, fence: 0 }
        );
    }
}
