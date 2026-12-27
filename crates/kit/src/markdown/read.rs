//! The parser's events as the blocks clients draw.
use super::escape;
use super::file::{File, file, picture};
use super::half_typed::{self, GUARD};
use super::inline::{self, TextRun};
use super::lines::{content, folded};
use super::{Block, BlockItem, Callout};
use pulldown_cmark::{
    BlockQuoteKind, CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd,
};
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

/// How many quotes and list items deep blocks go; what is deeper stands in the deepest. A client
/// draws, and frees, each level inside the one around it.
pub(super) const DEEPEST: usize = 10;

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
}

/// The blocks of a text that `lines.rs` made ready, added to `out`. The parser takes a link's
/// definition out of the text; one that led no link, or has a title, is text like any other.
pub(super) fn blocks(text: &str, out: &mut Vec<Block>) {
    parsed(text, 0, out);
}

/// [`blocks`] of a text that may still be typed.
pub(super) fn typed_blocks(text: &str, out: &mut Vec<Block>) {
    let whole = out.len();
    // Where the parser finds no picture after all, as in code, the text is read as it is.
    if half_typed::picture(text).is_none_or(|text| !parsed(&text, 0, out)) {
        out.truncate(whole);
        parsed(text, 0, out);
    }
}

/// `looks`: how often what the parser took has been put back. Whether a half-typed picture was
/// among them.
fn parsed(text: &str, looks: u8, out: &mut Vec<Block>) -> bool {
    let mut reader = Reader::new(text);
    let mut parser = Parser::new_ext(text, options()).into_offset_iter();
    for (event, range) in parser.by_ref() {
        reader.event(event, range);
    }
    let mut plain: Vec<usize> = parser
        .reference_definitions()
        .iter()
        .filter(|(label, definition)| {
            definition.title.is_some()
                || inline::link_target(&definition.dest).is_none()
                || !reader.used.contains(&folded(label))
        })
        .map(|(_, definition)| definition.span.start)
        .collect();
    if plain.is_empty() || looks > 1 {
        let typing = reader.typing;
        out.append(&mut reader.finish());
        return typing;
    }
    if looks == 0 {
        plain.sort_unstable();
    } else {
        // One gone leaves the next with its label to be taken: none may be, after the first look.
        let starts = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1));
        plain = starts
            .map(|start| start + content(&text[start..]).0)
            .filter(|at| text[*at..].starts_with('['))
            .collect();
    }
    let mut marked = String::with_capacity(text.len() + plain.len() * GUARD.len_utf8());
    let mut last = 0;
    for at in plain {
        marked.push_str(&text[last..at]);
        marked.push(GUARD);
        last = at;
    }
    marked.push_str(&text[last..]);
    parsed(&marked, looks + 1, out)
}

/// One line that is inline Markdown whatever it starts with.
pub(super) fn line(line: &str) -> Vec<TextRun> {
    // A mark that starts no block, and that emphasis may follow.
    const LEAD: char = '§';
    let text = super::lines::single(LEAD, line);
    let mut found = Vec::new();
    blocks(&text, &mut found);
    let mut runs = match found.into_iter().next() {
        Some(Block::Paragraph { runs }) => runs,
        _ => return vec![TextRun::plain(line)],
    };
    if let Some(first) = runs.first_mut() {
        first.text.drain(..LEAD.len_utf8().min(first.text.len()));
        if first.text.is_empty() {
            runs.remove(0);
        }
    }
    runs
}

/// Blocks being gathered: the text's, a quote's, a list's items, or an item's.
enum Level {
    Quote(Option<Callout>, Vec<Block>),
    List {
        /// The number the last item was written with, the one it shows, and whether the list
        /// began with one number twice.
        number: Option<(u64, u64, bool)>,
        items: Vec<BlockItem>,
        /// The items that stand apart from the one before, after a blank line.
        apart: Vec<usize>,
    },
    Item(BlockItem),
}

/// What an open mark has after its text.
#[derive(Clone, Copy, PartialEq)]
enum Tail {
    /// Nothing: it is drawn.
    Drawn,
    /// The rest of it as written, as its start was.
    Written,
    /// Its address, this long, in parentheses.
    Address(usize),
}

/// Emphasis or a link that is open.
#[derive(Clone)]
struct Open {
    style: TextRun,
    /// The link its text leads to; its place in the text tells one from the next.
    link: Option<(usize, Rc<str>)>,
    /// How far a bare address in it may reach.
    until: usize,
    /// Where its own text starts.
    from: usize,
    /// In a link, where no bare address is another.
    linked: bool,
    tail: Tail,
}

struct Reader<'a> {
    text: &'a str,
    /// Where the text ends but for blank space.
    typed: usize,
    /// It has a picture that is still being typed.
    typing: bool,
    blocks: Vec<Block>,
    levels: Vec<Level>,
    /// Quotes, lists and items open past [`DEEPEST`].
    deeper: usize,
    runs: Vec<TextRun>,
    /// The link of the last run, so a link's parts join without its address compared.
    last_link: Option<usize>,
    open: Vec<Open>,
    /// Bytes of link addresses still to give out: a long one on every word of a text would
    /// make far more than was written.
    budget: usize,
    pairs: escape::Pairs,
    /// Where the last text read ends.
    read: usize,
    /// The column the paragraph's first line starts at, in its quote if it is in one.
    edge: Option<usize>,
    /// Where what was read last ends, whatever it is.
    passed: usize,
    /// The text up to here is already shown: a bare address, or a link to a file.
    taken: usize,
    /// Labels of the definitions links led by.
    used: HashSet<String>,
    code: Option<(Option<String>, String)>,
    /// A table being read, and where its open cell ends.
    table: Option<Vec<Vec<Vec<TextRun>>>>,
    cell: Option<usize>,
}

impl<'a> Reader<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            typed: text.trim_end().len(),
            typing: false,
            blocks: Vec::new(),
            levels: Vec::new(),
            deeper: 0,
            runs: Vec::new(),
            last_link: None,
            open: Vec::new(),
            budget: 4 * text.len() + 100_000,
            pairs: escape::Pairs::of(text),
            read: 0,
            edge: None,
            passed: 0,
            taken: 0,
            used: HashSet::new(),
            code: None,
            table: None,
            cell: None,
        }
    }

    fn finish(mut self) -> Vec<Block> {
        self.paragraph();
        self.blocks
    }

    // MARK: Blocks

    fn add(&mut self, block: Block) {
        let into = match self.levels.last_mut() {
            None => &mut self.blocks,
            Some(Level::Quote(_, blocks)) => blocks,
            Some(Level::Item(item)) => &mut item.blocks,
            // Only what is too deep: the list's own items end first.
            Some(Level::List { items, .. }) => match items.last_mut() {
                Some(item) => &mut item.blocks,
                None => return,
            },
        };
        into.push(block);
    }

    fn take_runs(&mut self) -> Vec<TextRun> {
        self.open.clear();
        self.last_link = None;
        self.edge = None;
        inline::emails(std::mem::take(&mut self.runs))
    }

    /// The text gathered so far as a paragraph: an item's own text comes with no tags of its own.
    fn paragraph(&mut self) {
        let runs = self.take_runs();
        if !runs.is_empty() {
            self.add(Block::Paragraph { runs });
        }
    }

    fn enter(&mut self, level: Level) {
        self.paragraph();
        if self.deeper > 0 || self.levels.len() >= 2 * DEEPEST {
            self.deeper += 1;
        } else {
            self.levels.push(level);
        }
    }

    fn leave(&mut self) {
        self.paragraph();
        if self.deeper > 0 {
            self.deeper -= 1;
            return;
        }
        match self.levels.pop() {
            Some(Level::Quote(callout, blocks)) => self.add(Block::Quote { callout, blocks }),
            Some(Level::Item(item)) => {
                if let Some(Level::List { items, .. }) = self.levels.last_mut() {
                    items.push(item);
                }
            }
            Some(Level::List { apart, items, .. }) => {
                let mut items = items.into_iter();
                let mut from = 0;
                for to in apart {
                    let items = items.by_ref().take(to - from).collect();
                    self.add(Block::List {
                        items,
                        joined: false,
                    });
                    from = to;
                }
                let items = items.collect();
                self.add(Block::List {
                    items,
                    joined: false,
                });
            }
            None => {}
        }
    }

    /// The item written at `at`, under its own number; a list that begins with one number twice,
    /// as with `1.` on every line, counts on.
    fn item(&mut self, at: usize) -> Level {
        let source = self.text[at..].trim_start();
        let digits = source.bytes().take_while(u8::is_ascii_digit).count();
        let written = source[..digits].parse::<u64>().ok();
        let marker = match (self.levels.last_mut(), written) {
            (Some(Level::List { number, items, .. }), Some(written)) if self.deeper == 0 => {
                let counts = number.is_some_and(|(before, _, counts)| {
                    counts || items.len() == 1 && written == before
                });
                let shown = match *number {
                    Some((before, shown, _)) if counts && (before..=shown).contains(&written) => {
                        shown + 1
                    }
                    _ => written,
                };
                *number = Some((written, shown, counts));
                if shown == written {
                    format!("{}.", &source[..digits])
                } else {
                    format!("{shown}.")
                }
            }
            _ => "•".to_owned(),
        };
        if let Some(Level::List { items, apart, .. }) = self.levels.last_mut()
            && self.deeper == 0
            && !items.is_empty()
            && after_blank(self.text, at)
        {
            apart.push(items.len());
        }
        Level::Item(BlockItem {
            marker,
            checked: None,
            blocks: Vec::new(),
        })
    }

    fn event(&mut self, event: Event<'a>, range: Range<usize>) {
        let inline = match &event {
            Event::Start(tag) => matches!(
                tag,
                Tag::Emphasis
                    | Tag::Strong
                    | Tag::Strikethrough
                    | Tag::Link { .. }
                    | Tag::Image { .. }
            ),
            Event::End(_) | Event::Rule => false,
            _ => self.code.is_none(),
        };
        if inline && self.edge.is_none() && self.cell.is_none() {
            let line = self.text[..range.start].rfind('\n').map_or(0, |at| at + 1);
            let lead = &self.text[line..range.start];
            self.edge = Some(column(lead.strip_suffix('\\').unwrap_or(lead)));
        }
        let passed = (!matches!(event, Event::Start(_))).then_some(range.end);
        match event {
            Event::Start(tag) => self.start(tag, range),
            Event::End(tag) => self.end(tag, range),
            Event::Text(text) if self.code.is_some() => {
                if let Some((_, code)) = &mut self.code {
                    code.push_str(&text.replace(GUARD, ""));
                }
            }
            Event::Text(text) => self.write(&text, range),
            Event::Code(_) if range.start < self.taken => {}
            Event::Code(code) => self.write_code(&code),
            Event::Html(text) | Event::InlineHtml(text) => self.push(&text, false),
            Event::SoftBreak | Event::HardBreak => self.line_break(range),
            Event::Rule => {
                self.paragraph();
                self.add(Block::Rule);
            }
            Event::TaskListMarker(checked) => {
                if self.deeper == 0
                    && let Some(Level::Item(item)) = self.levels.last_mut()
                {
                    item.checked = Some(checked);
                    item.marker.clear();
                }
            }
            Event::InlineMath(text) | Event::DisplayMath(text) | Event::FootnoteReference(text) => {
                self.push(&text, false);
            }
        }
        self.passed = passed.unwrap_or(self.passed);
    }

    fn start(&mut self, tag: Tag<'a>, range: Range<usize>) {
        match tag {
            Tag::Paragraph | Tag::Heading { .. } | Tag::HtmlBlock => self.paragraph(),
            Tag::BlockQuote(kind) => self.enter(Level::Quote(kind.map(callout), Vec::new())),
            Tag::List(_) => self.enter(Level::List {
                number: None,
                items: Vec::new(),
                apart: Vec::new(),
            }),
            Tag::Item => {
                let item = self.item(range.start);
                self.enter(item);
            }
            Tag::CodeBlock(kind) => {
                self.paragraph();
                let language = match kind {
                    CodeBlockKind::Fenced(name) => {
                        Some(name.trim().to_owned()).filter(|name| !name.is_empty())
                    }
                    CodeBlockKind::Indented => None,
                };
                self.code = Some((language, String::new()));
            }
            Tag::Table(_) => {
                self.paragraph();
                self.table = Some(Vec::new());
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(rows) = &mut self.table {
                    rows.push(Vec::new());
                }
            }
            Tag::TableCell => self.cell = Some(range.end),
            Tag::Emphasis => self.style(range, 1, |run| run.italic = true),
            Tag::Strong => self.style(range, 2, |run| run.bold = true),
            Tag::Strikethrough => {
                let marks = if self.text[range.start..].starts_with("~~") {
                    2
                } else {
                    1
                };
                self.style(range, marks, |run| run.strike = true);
            }
            Tag::Link {
                link_type,
                dest_url,
                id,
                ..
            } => {
                self.uses(link_type, &id);
                self.link(&dest_url, range, link_type, false);
            }
            Tag::Image {
                link_type,
                dest_url,
                id,
                ..
            } => {
                self.uses(link_type, &id);
                self.link(&dest_url, range, link_type, true);
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd, range: Range<usize>) {
        match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock => self.paragraph(),
            TagEnd::Heading(level) => {
                let runs = self.take_runs();
                if runs.is_empty() {
                    // One of nothing is only its marks.
                    let source = self.text;
                    self.push(source[range.clone()].trim(), false);
                    self.paragraph();
                } else {
                    let level = level as u32;
                    self.add(Block::Heading { level, runs });
                }
            }
            TagEnd::BlockQuote(_) | TagEnd::List(_) | TagEnd::Item => self.leave(),
            TagEnd::CodeBlock => {
                if let Some((language, mut text)) = self.code.take() {
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    self.add(Block::Code { language, text });
                }
            }
            TagEnd::TableCell => {
                let runs = self.take_runs();
                self.cell = None;
                if let Some(row) = self.table.as_mut().and_then(|rows| rows.last_mut()) {
                    row.push(runs);
                }
            }
            TagEnd::Table => {
                let mut rows = self.table.take().unwrap_or_default().into_iter();
                let header = rows.next().unwrap_or_default();
                let rows = rows.collect();
                self.add(Block::Table { header, rows });
            }
            TagEnd::Emphasis
            | TagEnd::Strong
            | TagEnd::Strikethrough
            | TagEnd::Link
            | TagEnd::Image => {
                // What it holds is read: the rest is its own mark, or a link's address.
                let text = self.text;
                let from = self.passed.max(self.taken);
                match self.open.pop().map_or(Tail::Drawn, |open| open.tail) {
                    Tail::Written if from < range.end => {
                        self.push(&text[from..range.end], false);
                    }
                    Tail::Address(length) => {
                        let at = range.end - 1 - length;
                        self.push(&text[from..at - "](".len()], false);
                        self.push(" (", false);
                        self.push(&text[at..range.end], false);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    // MARK: Text

    /// What text here is in.
    fn around(&self) -> Open {
        self.open.last().cloned().unwrap_or(Open {
            style: TextRun::default(),
            link: None,
            until: self.cell.unwrap_or(self.text.len()),
            from: 0,
            linked: false,
            tail: Tail::Drawn,
        })
    }

    /// The next line, as far in from the paragraph's first as it was written.
    fn line_break(&mut self, range: Range<usize>) {
        let source = &self.text[range.start..];
        let next = source.find('\n').map_or("", |at| &source[at + 1..]);
        let text = next.trim_start_matches(['>', ' ', '\t']);
        let indent = column(&next[..next.len() - text.len()]);
        let more = indent.saturating_sub(self.edge.unwrap_or(0));
        if source.starts_with('\\') {
            // Most often a command going on on the next line.
            self.push("\\", false);
        }
        self.push("\n", false);
        self.push(&" ".repeat(more), false);
    }

    fn style(&mut self, range: Range<usize>, marks: usize, set: impl Fn(&mut TextRun)) {
        let mut open = self.around();
        // One tilde is not two, `2*3*4` is a sum, a mark in an address is the address's, and
        // bold still missing a mark stays as typed.
        let single = marks == 1 && self.text[range.start..].starts_with('~');
        let raw = single
            || self.sum(&range, marks)
            || range.start < self.taken
            || marks == 1
                && half_typed::half_closed(
                    self.text,
                    range.start,
                    range.end,
                    open.from,
                    self.typed,
                );
        open.tail = if raw { Tail::Written } else { Tail::Drawn };
        if raw {
            if range.start >= self.taken {
                let text = self.text;
                self.push(&text[range.start..range.start + marks], false);
            }
        } else {
            open.from = range.start + marks;
            open.until = range.end - marks;
            set(&mut open.style);
        }
        self.open.push(open);
    }

    fn uses(&mut self, link: LinkType, label: &str) {
        if matches!(
            link,
            LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut
        ) {
            self.used.insert(folded(label));
        }
    }

    /// Whether stars stand in a word or, two at a time, a number: `2*3*4`, `2**3**4`.
    fn sum(&self, range: &Range<usize>, marks: usize) -> bool {
        let source = self.text;
        let before = source[..range.start].chars().next_back();
        let first = source[range.start + marks..].chars().next();
        if !source[range.start..].starts_with('*') {
            return false;
        }
        if marks == 2 {
            return before.is_some_and(|c| c.is_ascii_digit())
                && first.is_some_and(|c| c.is_ascii_digit());
        }
        // Scripts with no spaces between words have their emphasis like this.
        before.is_some_and(|c| c.is_alphanumeric() && c < '\u{2E80}')
    }

    /// A link or an image opens. One that may not lead to its target shows as written:
    /// `handlers[name](event)`, `<key:value>`; to a file, as [`file`] says. A picture that comes as
    /// its own message is its description, or its name. An email address becomes a link with the bare ones.
    fn link(&mut self, target: &str, range: Range<usize>, kind: LinkType, image: bool) {
        let mut open = self.around();
        let source = self.text;
        let from = range.start + 1 + usize::from(image);
        let address = target.replace(GUARD, "");
        let typing = image && address.is_empty() && !target.is_empty();
        self.typing |= typing;
        let sent = match image {
            true if typing => Some(String::new()),
            true => picture(&address),
            false => None,
        };
        let own = inline::link_target(&address).filter(|_| sent.is_none());
        // An image that is a link's text leads where the link does.
        if open.link.is_none() {
            open.link = own.map(|link| (range.start + 1, link.into()));
        }
        let raw = own.is_none()
            && sent.is_none()
            && !(kind == LinkType::Email && inline::is_email(target));
        open.from = from;
        open.linked = true;
        open.style.image |= image && own.is_some();
        self.passed = from;
        open.tail = Tail::Drawn;
        if raw {
            let file = (kind == LinkType::Inline && !image).then(|| file(source, &range, target));
            match file.flatten() {
                Some(File::Alone(path)) => {
                    self.push(&path, false);
                    self.taken = range.end;
                }
                Some(File::Named) => open.tail = Tail::Address(target.len()),
                None => {
                    self.push(&source[range.start..from], false);
                    open.tail = Tail::Written;
                }
            }
        }
        let blank = |c: char| c.is_whitespace() || c == GUARD;
        let unnamed = source[from..range.end]
            .trim_start_matches(blank)
            .starts_with(']');
        self.open.push(open);
        if unnamed && !raw {
            // One with no text shows its address.
            self.push(sent.as_deref().unwrap_or(target), false);
        }
    }

    fn push(&mut self, text: &str, code: bool) {
        let kept;
        let text = if text.contains(GUARD) {
            kept = text.replace(GUARD, "");
            &kept
        } else {
            text
        };
        if text.is_empty() {
            return;
        }
        let none = (TextRun::default(), None);
        let (style, link) = match self.open.last() {
            Some(open) => (&open.style, open.link.as_ref()),
            None => (&none.0, none.1.as_ref()),
        };
        let run = TextRun {
            code,
            text: String::new(),
            link: None,
            ..*style
        };
        let id = link.map(|(id, _)| *id);
        if let Some(last) = self.runs.last_mut()
            && self.last_link == id
            && last.same_style(&run)
            && (id.is_some() || last.link.is_none())
        {
            last.text.push_str(text);
            return;
        }
        let link = link.and_then(|(_, link)| {
            self.budget = self.budget.checked_sub(link.len())?;
            Some(link.to_string())
        });
        self.last_link = id;
        self.runs.push(TextRun {
            text: text.to_owned(),
            link,
            ..run
        });
    }

    fn write_code(&mut self, code: &str) {
        self.push(code, true);
        // Code that is one address, as agents often quote them, still opens it.
        if self.last_link.is_none()
            && let Some(last) = self.runs.last_mut()
            && last.text == code
            && inline::only_address(code)
        {
            last.link = Some(code.to_owned());
        }
    }

    /// Text at a place in the source, with the addresses written bare in it as links.
    fn write(&mut self, text: &str, range: Range<usize>) {
        let after = std::mem::replace(&mut self.read, range.end);
        if range.start > after.max(self.taken)
            && self.text[..range.start].ends_with('\\')
            && !escape::is_mark(self.text, range.start, &self.pairs, self.cell.is_some())
        {
            self.push("\\", false);
        }
        // Text the parser changed (an entity) stands for no other part of the source.
        let same = self.text.get(range.clone()) == Some(text);
        if range.start < self.taken {
            if same && range.end > self.taken {
                let source = self.text;
                self.write(&source[self.taken..range.end], self.taken..range.end);
            }
            return;
        }
        let (linked, until) = match self.open.last() {
            Some(open) => (open.linked, open.until),
            None => (false, self.cell.unwrap_or(self.text.len())),
        };
        if !same || linked {
            self.push(text, false);
            return;
        }
        let source = self.text;
        let mut at = range.start;
        let mut from = at;
        while let Some(start) = inline::address_start(source, from, range.end) {
            let Some(found) = inline::address(source, start, until.max(range.end), true) else {
                from = start + 1;
                continue;
            };
            self.push(&source[at..start], false);
            let style = self.open.last().map(|open| &open.style);
            let run = TextRun {
                text: found.text,
                link: Some(found.link),
                ..style.map_or_else(TextRun::default, |style| TextRun {
                    text: String::new(),
                    link: None,
                    ..*style
                })
            };
            self.runs.push(run);
            self.last_link = None;
            self.taken = found.end;
            if found.end >= range.end {
                return;
            }
            at = found.end;
            from = at;
        }
        self.push(&source[at..range.end], false);
    }
}

/// How many columns wide the start of a line is, from the last quote mark in it.
fn column(lead: &str) -> usize {
    let lead = match lead.rfind('>') {
        Some(at) => lead[at + 1..].strip_prefix(' ').unwrap_or(&lead[at + 1..]),
        None => lead,
    };
    let mut columns = 0;
    for c in lead.chars().filter(|c| *c != GUARD) {
        columns += if c == '\t' { 4 - columns % 4 } else { 1 };
    }
    columns
}

/// Whether the line before the one at `at` is blank, in its quote if it is in one; one of a tab
/// is only what `lines.rs` put there.
fn after_blank(text: &str, at: usize) -> bool {
    let above = text[..at].rfind('\n').map_or("", |end| &text[..end]);
    let line = &above[above.rfind('\n').map_or(0, |start| start + 1)..];
    line.trim_matches(['>', ' ']).is_empty()
}

fn callout(kind: BlockQuoteKind) -> Callout {
    match kind {
        BlockQuoteKind::Note => Callout::Note,
        BlockQuoteKind::Tip => Callout::Tip,
        BlockQuoteKind::Important => Callout::Important,
        BlockQuoteKind::Warning => Callout::Warning,
        BlockQuoteKind::Caution => Callout::Caution,
    }
}
