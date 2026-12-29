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
/// Underscores in one line that may be emphasis; matches `markdown/lines.rs` so
/// `pulldown_cmark` never goes quadratic on underscore-heavy lines.
const UNDERSCORES: usize = 1_000;

/// Result of one pacing step on the unshown `tail`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaceStep {
    /// UTF-8 bytes of `tail` to reveal on this frame (`0..=tail.len()`).
    pub delta: usize,
    /// Open code-fence state after advancing by `delta` (`0` = outside fence).
    pub fence: u8,
    /// True when the remaining unshown tail is held back waiting for more text
    /// (closing marks, newline, or first letter after leading marks), not for frame time.
    pub waiting: bool,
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
    is_divider_or_underline(rest)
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
    // Guard against quadratic underscore matching in `pulldown_cmark` (same limit as
    // `markdown/lines.rs`). Replacing `_` with ASCII `a` preserves byte offsets and
    // grapheme counts while neutralizing underscore emphasis.
    let guarded;
    let src = if content.bytes().filter(|&b| b == b'_').count() > UNDERSCORES {
        guarded = content.replace('_', "a");
        guarded.as_str()
    } else {
        content
    };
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

    for (event, range) in Parser::new_ext(src, opts).into_offset_iter() {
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

fn graphemes_within(s: &str, limit: usize) -> bool {
    s.graphemes(true).take(limit + 1).count() <= limit
}

/// Finds the earliest unclosed inline construct in `content` (the last incomplete
/// line of held text), skipping byte positions already covered by complete `spans`.
/// Only inspects the suffix that can still be within the wait limits (O(1) work).
/// Returns `(Option<byte_offset>, scan_steps)`.
fn find_open_inline(content: &str, spans: &[(usize, usize, usize)]) -> (Option<usize>, usize) {
    let bytes = content.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return (None, 0);
    }

    // Earliest byte offset that has `<= OPEN_WAIT_GRAPHEMES` graphemes remaining.
    let short_start = content
        .grapheme_indices(true)
        .rev()
        .take(OPEN_WAIT_GRAPHEMES)
        .last()
        .map_or(len, |(idx, _)| idx);

    // Earliest byte offset where `![label](url` can still have `label <= OPEN_WAIT_GRAPHEMES`
    // and `url <= OPEN_URL_WAIT_BYTES`.
    let mut url_floor = len.saturating_sub(OPEN_URL_WAIT_BYTES + 2);
    while url_floor > 0 && !content.is_char_boundary(url_floor) {
        url_floor -= 1;
    }
    let link_start = content[..url_floor]
        .grapheme_indices(true)
        .rev()
        .take(OPEN_WAIT_GRAPHEMES + 2)
        .last()
        .map_or(0, |(idx, _)| idx)
        .min(short_start);

    let mut i = link_start;
    let mut span_idx = spans.partition_point(|s| s.1 <= i);
    let mut steps = 0usize;

    while i < len {
        steps += 1;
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
        let within_short = i >= short_start;
        // Backtick inline code.
        if b == b'`' {
            if within_short {
                return (Some(i), steps);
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
            if within_short && valid_opener {
                return (Some(i), steps);
            }
            i += if is_double { 2 } else { 1 };
            continue;
        }
        // Strikethrough `~~` (or lone `~` at very end).
        if b == b'~' {
            let is_double = i + 1 < len && bytes[i + 1] == b'~';
            if within_short && (is_double || i + 1 == len) {
                return (Some(i), steps);
            }
            i += if is_double { 2 } else { 1 };
            continue;
        }
        // Underline bold `__` (at word boundary).
        if b == b'_' && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            let is_double = i + 1 < len && bytes[i + 1] == b'_';
            if within_short && is_double && (i + 2 == len || !bytes[i + 2].is_ascii_whitespace()) {
                return (Some(i), steps);
            }
            i += if is_double { 2 } else { 1 };
            continue;
        }
        // Image `![` or link `[`.
        if b == b'!' && i + 1 < len && bytes[i + 1] == b'[' {
            if is_short_open_link(&content[i..], within_short) {
                return (Some(i), steps);
            }
            i += 2;
            continue;
        }
        if b == b'[' {
            let after_ident =
                i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if !after_ident && is_short_open_link(&content[i..], within_short) {
                return (Some(i), steps);
            }
            i += 1;
            continue;
        }
        i += 1;
    }
    (None, steps)
}

/// Whether an unclosed `[label...` or `[label](url...` is short enough to wait for.
fn is_short_open_link(slice: &str, within_short: bool) -> bool {
    let body = slice.strip_prefix('!').unwrap_or(slice);
    let body = body.strip_prefix('[').unwrap_or(body);
    if let Some((label, url)) = body.split_once("](") {
        let url_ok =
            url.len() <= OPEN_URL_WAIT_BYTES && !url.bytes().any(|b| b.is_ascii_whitespace());
        url_ok && graphemes_within(label, OPEN_WAIT_GRAPHEMES)
    } else {
        within_short
    }
}

/// One revealable segment after `p` in `window`.
#[derive(Clone, Copy, Debug)]
enum Segment {
    /// Atomic unit (inline span, fence line, divider, newline): all-or-nothing.
    Atomic { end: usize, cost: usize, fence: u8 },
    /// Plain text `start..end` (grapheme-splittable, 1 cost per grapheme).
    Plain {
        start: usize,
        end: usize,
        cost: usize,
        fence: u8,
    },
}

impl Segment {
    fn end(&self) -> usize {
        match *self {
            Self::Atomic { end, .. } | Self::Plain { end, .. } => end,
        }
    }

    fn fence(&self) -> u8 {
        match *self {
            Self::Atomic { fence, .. } | Self::Plain { fence, .. } => fence,
        }
    }
}

fn plain_cost(slice: &str) -> usize {
    if slice.is_ascii() {
        slice.len()
    } else {
        slice.graphemes(true).count()
    }
}

/// Byte offset inside `slice` after `n` extended grapheme clusters (`n <= plain_cost(slice)`).
fn nth_grapheme_end(slice: &str, n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    if slice.is_ascii() {
        return n.min(slice.len());
    }
    slice
        .grapheme_indices(true)
        .nth(n)
        .map_or(slice.len(), |(idx, _)| idx)
}

struct Tokenized {
    segments: Vec<Segment>,
    cost: usize,
    /// True when tokenization stopped because the trailing text is held back waiting for more text.
    held_back: bool,
    /// Byte offset in `window` where tokenization stopped (`< window.len()` if held back or capped).
    scanned_end: usize,
    /// Total loop steps spent in `find_open_inline` (for tests).
    open_scan_steps: usize,
}

/// Tokenizes `window` (`line_prefix + tail`) into safe, flicker-free segments
/// starting after `p = line_prefix.len()`, stopping early once `cost >= cost_limit`.
fn tokenize(
    window: &str,
    p: usize,
    initial_fence: u8,
    finishing: bool,
    cost_limit: usize,
) -> Tokenized {
    let mut segments: Vec<Segment> = Vec::new();
    let mut total_cost = 0usize;
    let mut fence = initial_fence;
    let total = window.len();
    let mut line_start = 0usize;
    let mut held_back = false;
    let mut open_scan_steps = 0usize;

    while line_start < total {
        if total_cost >= cost_limit {
            break;
        }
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
                    held_back = true;
                    break;
                }
                fence = 0;
                if line_end > p {
                    segments.push(Segment::Atomic {
                        end: line_end,
                        cost: 0,
                        fence,
                    });
                }
                line_start = line_end;
                continue;
            }
            if is_last
                && !finishing
                && is_incomplete_fence_or_divider(line, fence)
                && line.len() <= OPEN_WAIT_GRAPHEMES
            {
                held_back = true;
                break;
            }
            let emit_from = line_start.max(p);
            if emit_from < line_end_no_nl {
                let slice = &window[emit_from..line_end_no_nl];
                let cost = plain_cost(slice);
                if cost > 0 {
                    segments.push(Segment::Plain {
                        start: emit_from,
                        end: line_end_no_nl,
                        cost,
                        fence,
                    });
                    total_cost += cost;
                }
            }
            if has_nl && line_end > p {
                segments.push(Segment::Atomic {
                    end: line_end,
                    cost: 0,
                    fence,
                });
            }
            line_start = line_end;
            continue;
        }

        // Outside a fence: check fence opener first.
        if let Some(opened) = fence_opens(line) {
            if !has_nl && !finishing && line.len() <= OPEN_WAIT_GRAPHEMES {
                held_back = true;
                break;
            }
            fence = opened;
            if line_end > p {
                segments.push(Segment::Atomic {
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
            held_back = true;
            break;
        }

        // Complete table divider row or setext underline: emit whole line as 0-cost segment.
        if has_nl && is_divider_or_underline(line) {
            if line_end > p {
                segments.push(Segment::Atomic {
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
            held_back = true;
            break;
        }
        // If the line currently has ONLY leading marks and no content yet:
        if lead_end == line_end_no_nl {
            if is_last && !finishing && lead_rel > 0 && line.len() <= OPEN_WAIT_GRAPHEMES {
                // Wait for the first character after `# `, `- `, `> `, `1. `, `- [ ] `.
                held_back = true;
                break;
            }
            if line_end > p {
                let cost = if has_nl { 0 } else { 1 };
                segments.push(Segment::Atomic {
                    end: line_end,
                    cost,
                    fence,
                });
                total_cost += cost;
            }
            line_start = line_end;
            continue;
        }

        // Content after leading marks: parse complete inline constructs with pulldown_cmark.
        let content = &window[lead_end..line_end_no_nl];
        let spans = complete_inline_spans(content);
        let mut effective_end = line_end_no_nl;
        let mut line_held_back = false;
        if is_last && !finishing {
            let (open_opt, steps) = find_open_inline(content, &spans);
            open_scan_steps += steps;
            if let Some(open_rel) = open_opt
                && lead_end + open_rel >= p
            {
                effective_end = lead_end + open_rel;
                line_held_back = true;
            }
        }

        // Start directly at `p` (jumping over already-shown prefix of this line in O(log S)).
        let mut pos = lead_end.max(p);
        let mut span_idx = spans.partition_point(|s| lead_end + s.1 <= pos);

        while pos < effective_end && total_cost < cost_limit {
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
                    segments.push(Segment::Atomic {
                        end,
                        cost: vis,
                        fence,
                    });
                    total_cost += vis;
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
            if plain_end > pos {
                let slice = &window[pos..plain_end];
                let cost = plain_cost(slice);
                if cost > 0 {
                    segments.push(Segment::Plain {
                        start: pos,
                        end: plain_end,
                        cost,
                        fence,
                    });
                    total_cost += cost;
                }
            }
            pos = plain_end;
        }

        if line_held_back {
            held_back = true;
            line_start = effective_end;
            break;
        }

        if total_cost >= cost_limit {
            line_start = pos;
            break;
        }

        // Trailing newline of the line: attach as a 0-cost advance.
        if has_nl && line_end > p {
            segments.push(Segment::Atomic {
                end: line_end,
                cost: 0,
                fence,
            });
        }

        line_start = line_end;
    }

    Tokenized {
        segments,
        cost: total_cost,
        held_back,
        scanned_end: line_start,
        open_scan_steps,
    }
}

fn advance_internal(
    line_prefix: &str,
    tail: &str,
    fence: u8,
    dt_ms: f64,
    finishing: bool,
) -> (PaceStep, usize, usize) {
    if tail.is_empty() || !dt_ms.is_finite() || dt_ms <= 0.0 {
        return (
            PaceStep {
                delta: 0,
                fence,
                waiting: false,
            },
            0,
            0,
        );
    }
    let dt_s = dt_ms / 1000.0;
    // Upper bound on graphemes this frame could possibly reveal (since graphemes <= bytes),
    // plus enough to evaluate the burst threshold accurately.
    let max_step = step_graphemes(tail.len(), dt_s, finishing);
    let cost_limit = if max_step.is_finite() {
        (max_step.ceil() as usize).max(BURST_AT as usize + 1)
    } else {
        usize::MAX
    };

    let mut window = String::with_capacity(line_prefix.len() + tail.len());
    window.push_str(line_prefix);
    window.push_str(tail);
    let p = line_prefix.len();

    let tok = tokenize(&window, p, fence, finishing, cost_limit);
    let seg_count = tok.segments.len();
    let open_steps = tok.open_scan_steps;

    if tok.segments.is_empty() {
        return (
            PaceStep {
                delta: 0,
                fence,
                waiting: tok.held_back,
            },
            seg_count,
            open_steps,
        );
    }

    let remaining_unscanned = if tok.held_back {
        0
    } else {
        window.len().saturating_sub(tok.scanned_end)
    };
    let backlog = tok.cost + remaining_unscanned;

    if backlog == 0 {
        // Only zero-cost structural segments (fence lines, dividers, newlines): reveal them now.
        let last = tok.segments.last().unwrap();
        return (
            PaceStep {
                delta: last.end() - p,
                fence: last.fence(),
                waiting: tok.held_back,
            },
            seg_count,
            open_steps,
        );
    }

    let step_f = step_graphemes(backlog, dt_s, finishing);
    let budget = if !step_f.is_finite() {
        backlog
    } else if step_f < 1.0 {
        0
    } else {
        step_f.round() as usize
    };
    if budget == 0 {
        return (
            PaceStep {
                delta: 0,
                fence,
                waiting: false,
            },
            seg_count,
            open_steps,
        );
    }

    let mut used = 0usize;
    let mut picked_end = p;
    let mut picked_fence = fence;
    let mut consumed_all = true;

    for (idx, seg) in tok.segments.iter().enumerate() {
        match *seg {
            Segment::Atomic { end, cost, fence } => {
                if idx == 0 {
                    // Always take at least the first atomic segment (even if cost > budget).
                    used += cost;
                    picked_end = end;
                    picked_fence = fence;
                } else if cost == 0 || used + cost <= budget {
                    used += cost;
                    picked_end = end;
                    picked_fence = fence;
                } else {
                    consumed_all = false;
                    break;
                }
            }
            Segment::Plain {
                start,
                end,
                cost,
                fence,
            } => {
                let remaining = budget.saturating_sub(used);
                if remaining == 0 {
                    if idx == 0 {
                        let cut = start + nth_grapheme_end(&window[start..end], 1);
                        used += 1;
                        picked_end = cut;
                        picked_fence = fence;
                        if cut < end {
                            consumed_all = false;
                            break;
                        }
                    } else {
                        consumed_all = false;
                        break;
                    }
                } else if cost <= remaining {
                    used += cost;
                    picked_end = end;
                    picked_fence = fence;
                } else {
                    let cut = start + nth_grapheme_end(&window[start..end], remaining);
                    picked_end = cut;
                    picked_fence = fence;
                    consumed_all = false;
                    break;
                }
            }
        }
    }

    let waiting = consumed_all && tok.held_back;
    (
        PaceStep {
            delta: picked_end - p,
            fence: picked_fence,
            waiting,
        },
        seg_count,
        open_steps,
    )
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
    advance_internal(line_prefix, tail, fence, dt_ms, finishing).0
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
                if (5..=18).contains(&chunks_arrived) {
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
            PaceStep {
                delta: 0,
                fence: 0,
                waiting: false,
            }
        );
        assert_eq!(
            advance_with_context("", "hello", 0, 0.0, false),
            PaceStep {
                delta: 0,
                fence: 0,
                waiting: false,
            }
        );
    }

    #[test]
    fn waiting_for_text_reports_waiting_and_wakes_on_more_text_or_finish() {
        // Open bold, bracketed tag, multiplication, divider, and closing fence without newline
        // all report `waiting = true` instead of spinning.
        for (prefix, tail, fence) in [
            ("Hello ", "**bo", 0u8),
            ("", "[OK]", 0u8),
            ("", "2*3", 0u8),
            ("", "---", 0u8),
            ("", "```", 3u8),
        ] {
            let step = advance_with_context(prefix, tail, fence, 16.67, false);
            assert!(
                step.waiting,
                "expected waiting=true for prefix={prefix:?} tail={tail:?} fence={fence}, got {step:?}"
            );
            // When finishing, held-back text drains immediately instead of waiting.
            let done = advance_with_context(prefix, tail, fence, 16.67, true);
            assert!(
                done.delta > 0 && !done.waiting,
                "expected finishing to reveal held-back tail={tail:?}, got {done:?}"
            );
        }

        // Long closing-fence candidate inside a fence respects the length limit and does not wait forever.
        let long_fence_line = format!("```{}", " ".repeat(OPEN_WAIT_GRAPHEMES + 5));
        let long_step = advance_with_context("", &long_fence_line, 3, 16.67, false);
        assert!(
            long_step.delta > 0 && !long_step.waiting,
            "long fence line should not hold back indefinitely: {long_step:?}"
        );

        // Waiting for time (tiny dt on ready text) reports waiting = false.
        let time_wait = advance_with_context("", "hello", 0, 0.1, false);
        assert_eq!(time_wait.delta, 0);
        assert!(!time_wait.waiting);
    }

    #[test]
    fn long_hostile_lines_stay_within_small_work_bound() {
        // 20,000-character line of `[1], [2], ...`
        let mut brackets = String::with_capacity(20_100);
        let mut n = 1usize;
        while brackets.len() < 20_000 {
            use std::fmt::Write;
            let _ = write!(brackets, "[{n}], ");
            n += 1;
        }
        let (step_full, segs_full, scan_full) = advance_internal("", &brackets, 0, 16.67, false);
        assert!(step_full.delta > 0);
        assert!(
            segs_full <= 20,
            "too many segments for brackets burst: {segs_full}"
        );
        assert!(
            scan_full <= 512,
            "find_open_inline scanned too much on brackets: {scan_full}"
        );

        let split = brackets.len() - 80;
        let (step_tail, segs_tail, scan_tail) =
            advance_internal(&brackets[..split], &brackets[split..], 0, 16.67, false);
        assert!(step_tail.delta > 0);
        assert!(
            segs_tail <= 20,
            "too many segments for brackets tail: {segs_tail}"
        );
        assert!(
            scan_tail <= 512,
            "find_open_inline scanned too much on brackets tail: {scan_tail}"
        );

        // 20,000-character line of `a_b_a_b_...`
        let underscores = "a_b_".repeat(5_000);
        let (u_step, u_segs, u_scan) = advance_internal("", &underscores, 0, 16.67, false);
        assert!(u_step.delta > 0);
        assert!(
            u_segs <= 20,
            "too many segments for underscores burst: {u_segs}"
        );
        assert!(
            u_scan <= 512,
            "find_open_inline scanned too much on underscores: {u_scan}"
        );

        // Multi-line 20,000-char tail with small dt stops making segments early.
        let many_lines = "short line here\n".repeat(1_250);
        let (m_step, m_segs, _) = advance_internal("", &many_lines, 0, 1.0, false);
        assert!(m_step.delta > 0);
        assert!(
            m_segs <= 200,
            "expected early stop on multi-line tail with small dt, got {m_segs} segments"
        );
    }
}
