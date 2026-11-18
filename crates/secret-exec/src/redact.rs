//! Stream-safe redaction: every occurrence of a value or a form of it becomes [`MARKER`],
//! however the stream is split into reads.
//!
//! The forms of a value: the value without trailing line breaks (they stay in the output),
//! and the standard and URL-safe base64 of the value with and without them, padded and
//! unpadded, plus the part of each that stays the same when the value sits at any offset
//! inside a longer base64 text (`Basic` credentials). The base64 forms count only from 8
//! characters, so a short value's encoding does not blank common text.
//!
//! Bytes covered by any occurrence, overlapping or adjacent ones together, become one
//! marker. One Aho-Corasick pass finds them; after each read the redactor writes everything
//! except the longest tail that could still grow into a form, so output that cannot start
//! one goes out at once and a value split across reads is still caught. The held tail is
//! shorter than the longest form (a value's length, or its base64's). Output that ends in
//! a possible start of a form waits for the next read or the end, so a prompt ending that
//! way shows late; flushing it early would let a split value out.

use zeroize::{Zeroize, Zeroizing};

/// What replaces a value in the output.
pub const MARKER: &[u8] = b"[secret]";

/// Base64 forms shorter than this are not looked for.
const MIN_ENCODED: usize = 8;

/// The most a redactor takes in before it writes, so its buffer never grows.
const CHUNK: usize = 16 * 1024;

pub(crate) const STANDARD: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
pub(crate) const URL_SAFE: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// One state of the automaton: a prefix of some form.
#[derive(Clone, Copy, Default)]
struct Node {
    /// The prefix's length.
    depth: u32,
    /// The longest proper suffix of this prefix that is a prefix of some form.
    fail: u32,
    /// The longest form ending here, 0 when none does.
    matched: u32,
    /// The longest suffix of this prefix that some form extends: what must be held.
    open: u32,
    /// Children are contiguous, sorted by byte.
    first: u32,
    children: u16,
    /// The byte that leads here from the parent.
    byte: u8,
}

/// The forms of a set of values, compiled. Built once per command and shared by the
/// redactors of its stdout and stderr; zeroed when dropped.
pub struct Patterns {
    nodes: Vec<Node>,
    root: Box<[u32; 256]>,
    longest: usize,
}

impl Patterns {
    /// The forms of these values; empty values are skipped.
    pub fn new<'a>(values: impl IntoIterator<Item = &'a [u8]>) -> Self {
        let mut forms = Vec::new();
        for value in values {
            forms_of(value, &mut forms);
        }
        build(forms)
    }

    /// Whether there is nothing to redact.
    pub fn is_empty(&self) -> bool {
        self.longest == 0
    }

    /// The longest form's length; what a redactor holds is shorter.
    pub fn longest(&self) -> usize {
        self.longest
    }

    fn child(&self, node: usize, byte: u8) -> Option<usize> {
        let node = &self.nodes[node];
        let first = node.first as usize;
        let children = &self.nodes[first..first + node.children as usize];
        children
            .binary_search_by_key(&byte, |child| child.byte)
            .ok()
            .map(|index| first + index)
    }

    fn step(&self, mut state: usize, byte: u8) -> usize {
        loop {
            if state == 0 {
                return self.root[byte as usize] as usize;
            }
            if let Some(next) = self.child(state, byte) {
                return next;
            }
            state = self.nodes[state].fail as usize;
        }
    }
}

impl Drop for Patterns {
    fn drop(&mut self) {
        for node in &mut self.nodes {
            node.byte.zeroize();
        }
        self.root.zeroize();
    }
}

/// Redacts one stream: [`feed`](Self::feed) each read, [`finish`](Self::finish) at its end.
pub struct Redactor<'p> {
    patterns: &'p Patterns,
    state: usize,
    /// Read bytes not yet written, from `start`; never reallocated.
    buf: Zeroizing<Vec<u8>>,
    start: usize,
    /// Covered ranges in `buf`, sorted, neither overlapping nor touching.
    covered: Vec<(usize, usize)>,
    /// Whether the last byte written was covered: a range that continues it adds no marker.
    in_run: bool,
}

impl<'p> Redactor<'p> {
    pub fn new(patterns: &'p Patterns) -> Self {
        Self {
            patterns,
            state: 0,
            buf: Zeroizing::new(Vec::with_capacity(patterns.longest + CHUNK)),
            start: 0,
            covered: Vec::new(),
            in_run: false,
        }
    }

    /// Takes in a read and appends to `out` all of the redacted stream that no later read
    /// can change.
    pub fn feed(&mut self, input: &[u8], out: &mut Vec<u8>) {
        for piece in input.chunks(CHUNK) {
            self.make_room(piece.len());
            for &byte in piece {
                self.buf.push(byte);
                self.state = self.patterns.step(self.state, byte);
                let matched = self.patterns.nodes[self.state].matched as usize;
                if matched > 0 {
                    let end = self.buf.len();
                    self.cover(end - matched, end);
                }
            }
            let open = self.patterns.nodes[self.state].open as usize;
            self.emit(self.buf.len() - open, out);
        }
    }

    /// Ends the stream: appends what was held, redacted, and starts over.
    pub fn finish(&mut self, out: &mut Vec<u8>) {
        self.emit(self.buf.len(), out);
        self.buf.zeroize();
        self.start = 0;
        self.state = 0;
        self.covered.clear();
        self.in_run = false;
    }

    /// The bytes held for the next read: a prefix of some form.
    pub fn held(&self) -> usize {
        self.buf.len() - self.start
    }

    fn cover(&mut self, mut start: usize, end: usize) {
        debug_assert!(start >= self.start, "a match starts in what was written");
        while let Some(&(from, to)) = self.covered.last() {
            if to < start {
                break;
            }
            start = start.min(from);
            self.covered.pop();
        }
        self.covered.push((start, end));
    }

    fn emit(&mut self, boundary: usize, out: &mut Vec<u8>) {
        debug_assert!(boundary >= self.start);
        let mut at = self.start;
        let mut done = 0;
        for index in 0..self.covered.len() {
            let (from, to) = self.covered[index];
            if from >= boundary {
                break;
            }
            if from > at {
                out.extend_from_slice(&self.buf[at..from]);
                self.in_run = false;
            }
            if !self.in_run {
                out.extend_from_slice(MARKER);
                self.in_run = true;
            }
            if to > boundary {
                self.covered[index].0 = boundary;
                at = boundary;
                break;
            }
            at = to;
            done = index + 1;
        }
        if at < boundary {
            out.extend_from_slice(&self.buf[at..boundary]);
            self.in_run = false;
        }
        self.covered.drain(..done);
        self.start = boundary;
    }

    /// Moves the held bytes to the front when `more` would not fit, zeroing where they were.
    fn make_room(&mut self, more: usize) {
        if self.buf.len() + more <= self.buf.capacity() {
            return;
        }
        let (start, len) = (self.start, self.buf.len());
        self.buf.copy_within(start..len, 0);
        self.buf[len - start..len].zeroize();
        self.buf.truncate(len - start);
        for range in &mut self.covered {
            range.0 -= start;
            range.1 -= start;
        }
        self.start = 0;
    }
}

/// Redacts a whole text at once.
pub fn redact<'a>(values: impl IntoIterator<Item = &'a [u8]>, text: &[u8]) -> Vec<u8> {
    let patterns = Patterns::new(values);
    let mut redactor = Redactor::new(&patterns);
    let mut out = Vec::with_capacity(text.len());
    redactor.feed(text, &mut out);
    redactor.finish(&mut out);
    out
}

/// A value without its trailing line breaks.
pub(crate) fn trim_line_breaks(value: &[u8]) -> &[u8] {
    let mut end = value.len();
    while end > 0 && matches!(value[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &value[..end]
}

/// Every form of a value looked for. Trailing line breaks are not secret: the literal form
/// leaves them out, so they stay in the output. A value of line breaks alone has no forms.
pub(crate) fn forms_of(value: &[u8], forms: &mut Vec<Zeroizing<Vec<u8>>>) {
    let trimmed = trim_line_breaks(value);
    if trimmed.is_empty() {
        return;
    }
    forms.push(Zeroizing::new(trimmed.to_vec()));
    let sources: &[&[u8]] = if trimmed.len() == value.len() {
        &[value]
    } else {
        &[value, trimmed]
    };
    for &source in sources {
        for alphabet in [STANDARD, URL_SAFE] {
            let padded = encode(source, alphabet);
            let unpadded = padded.iter().take_while(|&&c| c != b'=').count();
            push_encoded(forms, &padded[..unpadded]);
            push_encoded(forms, &padded);
            for shift in 0..3 {
                push_encoded(forms, &embedded(source, shift, alphabet));
            }
        }
    }
}

fn push_encoded(forms: &mut Vec<Zeroizing<Vec<u8>>>, form: &[u8]) {
    if form.len() >= MIN_ENCODED {
        forms.push(Zeroizing::new(form.to_vec()));
    }
}

pub(crate) fn encode(input: &[u8], alphabet: &[u8; 64]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(input.len().div_ceil(3) * 4));
    for group in input.chunks(3) {
        let byte = |index: usize| u32::from(group.get(index).copied().unwrap_or(0));
        let bits = Zeroizing::new(byte(0) << 16 | byte(1) << 8 | byte(2));
        let digit = |shift: u32| alphabet[(*bits >> shift & 63) as usize];
        out.push(digit(18));
        out.push(digit(12));
        out.push(if group.len() > 1 { digit(6) } else { b'=' });
        out.push(if group.len() > 2 { digit(0) } else { b'=' });
    }
    out
}

/// The characters of the value's base64 that do not depend on what surrounds it, when it
/// starts `shift` bytes past a 3-byte boundary of a longer encoded text.
fn embedded(value: &[u8], shift: usize, alphabet: &[u8; 64]) -> Zeroizing<Vec<u8>> {
    let mut shifted = Zeroizing::new(vec![0u8; shift + value.len()]);
    shifted[shift..].copy_from_slice(value);
    let encoded = encode(&shifted, alphabet);
    let first = (8 * shift).div_ceil(6);
    let end = 8 * (shift + value.len()) / 6;
    Zeroizing::new(encoded[first..end.max(first)].to_vec())
}

fn build(mut forms: Vec<Zeroizing<Vec<u8>>>) -> Patterns {
    forms.retain(|form| !form.is_empty());
    forms.sort_unstable_by(|a, b| a[..].cmp(&b[..]));
    forms.dedup_by(|a, b| a[..] == b[..]);
    let total: usize = forms.iter().map(|form| form.len()).sum();
    let longest = forms.iter().map(|form| form.len()).max().unwrap_or(0);
    assert!(
        total < u32::MAX as usize,
        "forms fit the automaton's indices"
    );

    // The trie, breadth first: each node's forms are a contiguous run of the sorted list,
    // so its children come out together and in byte order.
    let mut nodes = Vec::with_capacity(total + 1);
    let mut runs: Vec<(usize, usize)> = Vec::with_capacity(total + 1);
    nodes.push(Node::default());
    runs.push((0, forms.len()));
    let mut node = 0;
    while node < nodes.len() {
        let depth = nodes[node].depth as usize;
        let (mut low, high) = runs[node];
        if low < high && forms[low].len() == depth {
            nodes[node].matched = depth as u32;
            low += 1;
        }
        let first = nodes.len();
        while low < high {
            let byte = forms[low][depth];
            let mut next = low + 1;
            while next < high && forms[next][depth] == byte {
                next += 1;
            }
            nodes.push(Node {
                depth: depth as u32 + 1,
                byte,
                ..Node::default()
            });
            runs.push((low, next));
            low = next;
        }
        nodes[node].first = first as u32;
        nodes[node].children = (nodes.len() - first) as u16;
        node += 1;
    }
    drop(forms);

    let mut patterns = Patterns {
        nodes,
        root: Box::new([0; 256]),
        longest,
    };
    let root = patterns.nodes[0];
    for child in root.first as usize..(root.first as usize + root.children as usize) {
        patterns.root[patterns.nodes[child].byte as usize] = child as u32;
    }
    // Failure links in breadth-first order, so every shallower node is done first.
    for parent in 0..patterns.nodes.len() {
        let Node {
            first, children, ..
        } = patterns.nodes[parent];
        for child in first as usize..first as usize + children as usize {
            let byte = patterns.nodes[child].byte;
            let fail = if parent == 0 {
                0
            } else {
                let mut state = patterns.nodes[parent].fail as usize;
                loop {
                    if let Some(next) = patterns.child(state, byte) {
                        break next;
                    }
                    if state == 0 {
                        break 0;
                    }
                    state = patterns.nodes[state].fail as usize;
                }
            };
            let fallback = patterns.nodes[fail];
            let node = &mut patterns.nodes[child];
            node.fail = fail as u32;
            if node.matched == 0 {
                node.matched = fallback.matched;
            }
            node.open = if node.children > 0 {
                node.depth
            } else {
                fallback.open
            };
        }
    }
    patterns
}
