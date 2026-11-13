//! Block structure of agent Markdown; inline styling is left to the renderer.
use crate::text::trim_spaces;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum Block {
    Heading {
        level: u32,
        text: String,
    },
    Paragraph {
        text: String,
    },
    Code {
        #[serde(skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        text: String,
    },
    Quote {
        text: String,
    },
    List {
        items: Vec<BlockItem>,
    },
    Table {
        header: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Rule,
    /// A tool call, as Claude Code shows it: `⏺ Bash(cargo test)`.
    Tool {
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
}

/// What a tool call does, for the icon the apps draw beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum ToolKind {
    /// Runs a command: Bash, Exec.
    Terminal,
    /// Reads a file.
    Read,
    /// Writes or edits a file.
    Edit,
    /// Searches files or names: Grep, Glob.
    Search,
    /// Fetches or searches the web.
    Web,
    /// Hands work to another agent: Task.
    Agent,
    /// Updates the todo list.
    Todo,
    Other,
}

impl ToolKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Read => "read",
            Self::Edit => "edit",
            Self::Search => "search",
            Self::Web => "web",
            Self::Agent => "agent",
            Self::Todo => "todo",
            Self::Other => "other",
        }
    }
}

/// The kind of a tool by its name, as Claude Code, Codex, OMP, and OpenCode name theirs.
pub fn tool_kind(name: &str) -> ToolKind {
    let key: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match key.as_str() {
        "bash" | "exec" | "shell" | "run" | "command" | "execcommand" | "bashoutput"
        | "killshell" | "killbash" | "terminal" | "python" => ToolKind::Terminal,
        "read" | "view" | "cat" | "notebookread" | "readfile" | "open" => ToolKind::Read,
        "edit" | "write" | "multiedit" | "notebookedit" | "update" | "create" | "patch"
        | "applypatch" | "writefile" | "editfile" | "strreplace" | "replace" => ToolKind::Edit,
        "grep" | "glob" | "search" | "find" | "ls" | "list" | "rg" | "codesearch" | "lsp" => {
            ToolKind::Search
        }
        "webfetch" | "websearch" | "fetch" | "browser" | "browse" | "web" | "url" => ToolKind::Web,
        "task" | "agent" | "subagent" | "delegate" => ToolKind::Agent,
        "todowrite" | "todoread" | "todo" | "updateplan" | "plan" => ToolKind::Todo,
        _ => ToolKind::Other,
    }
}

/// One tool-call line, `⏺ Bash(cargo test)`, as its tool's name and what it was given.
pub fn tool_call(line: &str) -> Option<(String, Option<String>)> {
    match tool(trim_spaces(line))? {
        Block::Tool { name, detail } => Some((name, detail)),
        _ => None,
    }
}

/// The newest tool call in a text, for a line that has nothing else to say.
pub fn last_tool_call(text: &str) -> Option<(String, Option<String>)> {
    text.lines().rev().find_map(tool_call)
}

/// A tool call as words, without the line's mark: `Bash(cargo test)`.
pub fn tool_text(name: &str, detail: Option<&str>) -> String {
    match detail {
        Some(detail) => format!("{name}({detail})"),
        None => name.to_owned(),
    }
}

/// One list item: `•`, `3.`, or empty for a checkbox.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct BlockItem {
    pub marker: String,
    pub depth: u32,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
}

fn tool(line: &str) -> Option<Block> {
    let rest = line.strip_prefix("⏺ ")?;
    let Some(open) = rest.find('(').filter(|_| rest.ends_with(')')) else {
        return (!rest.is_empty() && !rest.contains(' ')).then(|| Block::Tool {
            name: rest.to_owned(),
            detail: None,
        });
    };
    let name = &rest[..open];
    if name.is_empty() || name.contains(' ') {
        return None;
    }
    Some(Block::Tool {
        name: name.to_owned(),
        detail: Some(rest[open + 1..rest.len() - 1].to_owned()),
    })
}

fn heading(line: &str) -> Option<Block> {
    let hashes = line.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &line[hashes..];
    rest.starts_with(' ').then(|| Block::Heading {
        level: hashes as u32,
        text: trim_spaces(rest).to_owned(),
    })
}

fn list_item(line: &str) -> Option<BlockItem> {
    let body = line.trim_start_matches([' ', '\t']);
    let indent = line.len() - body.len();
    let mut chars = body.chars();
    let first = chars.next()?;
    let (mut marker, mut rest) = if "-*+".contains(first) && chars.as_str().starts_with(' ') {
        ("•".to_owned(), &body[2..])
    } else {
        let digits: String = body.chars().take_while(|c| c.is_numeric()).collect();
        let count = digits.chars().count();
        if count == 0 || count > 4 {
            return None;
        }
        let after = &body[digits.len()..];
        let rest = after
            .strip_prefix(['.', ')'])
            .and_then(|after| after.strip_prefix(' '))?;
        (format!("{digits}."), rest)
    };
    let mut checked = None;
    if let Some(after) = rest.strip_prefix("[ ] ") {
        checked = Some(false);
        rest = after;
    } else if let Some(after) = rest
        .strip_prefix("[x] ")
        .or_else(|| rest.strip_prefix("[X] "))
    {
        checked = Some(true);
        rest = after;
    }
    if checked.is_some() {
        marker.clear();
    }
    Some(BlockItem {
        marker,
        depth: (indent / 2) as u32,
        text: rest.to_owned(),
        checked,
    })
}

fn is_table_divider(line: &str) -> bool {
    let trimmed = trim_spaces(line);
    trimmed.starts_with('|') && trimmed.contains('-') && trimmed.chars().all(|c| "|-: ".contains(c))
}

fn cells(line: &str) -> Vec<String> {
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    line.split('|')
        .map(|cell| trim_spaces(cell).to_owned())
        .collect()
}

fn is_rule(trimmed: &str) -> bool {
    let mut marks = trimmed.chars().filter(|&c| c != ' ');
    let Some(first) = trimmed.chars().next() else {
        return false;
    };
    trimmed.chars().count() >= 3 && "-*_".contains(first) && marks.all(|c| c == first)
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    paragraph: Vec<String>,
    quote: Vec<String>,
    items: Vec<BlockItem>,
}

impl Builder {
    fn paragraph(&mut self) {
        if !self.paragraph.is_empty() {
            let text = std::mem::take(&mut self.paragraph).join("\n");
            self.blocks.push(Block::Paragraph { text });
        }
    }

    fn list(&mut self) {
        if !self.items.is_empty() {
            let items = std::mem::take(&mut self.items);
            self.blocks.push(Block::List { items });
        }
    }

    fn quote(&mut self) {
        if !self.quote.is_empty() {
            let text = std::mem::take(&mut self.quote).join("\n");
            self.blocks.push(Block::Quote { text });
        }
    }

    fn flush(&mut self) {
        self.paragraph();
        self.quote();
        self.list();
    }
}

/// The blocks of a message's Markdown.
pub fn blocks(text: &str) -> Vec<Block> {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Builder::default();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = trim_spaces(line);
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            out.flush();
            let fence = &trimmed[..3];
            let language = trim_spaces(&trimmed[3..]);
            let mut body = Vec::new();
            index += 1;
            while index < lines.len() && !trim_spaces(lines[index]).starts_with(fence) {
                body.push(lines[index]);
                index += 1;
            }
            out.blocks.push(Block::Code {
                language: (!language.is_empty()).then(|| language.to_owned()),
                text: body.join("\n"),
            });
            index += 1;
            continue;
        }
        index += 1;
        if trimmed.is_empty() {
            out.flush();
            continue;
        }
        if let Some(block) = heading(trimmed).or_else(|| tool(trimmed)) {
            out.flush();
            out.blocks.push(block);
            continue;
        }
        if out.paragraph.is_empty() && is_rule(trimmed) {
            out.flush();
            out.blocks.push(Block::Rule);
            continue;
        }
        if let Some(body) = trimmed.strip_prefix('>') {
            out.paragraph();
            out.list();
            out.quote
                .push(body.strip_prefix(' ').unwrap_or(body).to_owned());
            continue;
        }
        if trimmed.starts_with('|') && index < lines.len() && is_table_divider(lines[index]) {
            out.flush();
            let header = cells(trimmed);
            let mut rows = Vec::new();
            index += 1;
            while index < lines.len() && trim_spaces(lines[index]).starts_with('|') {
                rows.push(cells(trim_spaces(lines[index])));
                index += 1;
            }
            out.blocks.push(Block::Table { header, rows });
            continue;
        }
        if let Some(item) = list_item(line) {
            if !out.paragraph.is_empty() || !out.quote.is_empty() {
                let pending = std::mem::take(&mut out.items);
                out.flush();
                out.items = pending;
            }
            out.items.push(item);
            continue;
        }
        if let Some(last) = out.items.last_mut()
            && line.starts_with("  ")
        {
            last.text.push('\n');
            last.text.push_str(trimmed);
            continue;
        }
        if !out.quote.is_empty() || !out.items.is_empty() {
            out.flush();
        }
        out.paragraph.push(line.to_owned());
    }
    out.flush();
    out.blocks
}

/// The blocks as JSON, as the web client reads them.
/// The text without its tool-call lines (`⏺ Bash(cargo test)`), as a device
/// that hides tool calls shows it: blank lines they leave collapse, code is
/// kept as written, and text with no tool line comes back unchanged. Empty
/// when only tool calls were there.
pub fn without_tool_calls(text: &str) -> String {
    if !text.contains("⏺ ") {
        return text.to_owned();
    }
    let mut kept: Vec<&str> = Vec::new();
    let mut fence: Option<&str> = None;
    let mut removed = false;
    for line in text.split('\n') {
        let trimmed = trim_spaces(line.trim_end_matches('\r'));
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
            }
            kept.push(line);
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = Some(&trimmed[..3]);
            kept.push(line);
            continue;
        }
        if tool(trimmed).is_some() {
            removed = true;
            continue;
        }
        // A blank line straight after another, once a tool line between them is gone.
        if removed
            && trimmed.is_empty()
            && kept.last().is_some_and(|last| trim_spaces(last).is_empty())
        {
            continue;
        }
        kept.push(line);
    }
    if !removed {
        return text.to_owned();
    }
    kept.join("\n")
        .trim_matches(['\n', '\r', ' ', '\t'])
        .to_owned()
}

pub fn blocks_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    out.push('[');
    for (index, block) in blocks(text).iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        crate::json::block(&mut out, block);
    }
    out.push(']');
    out
}
