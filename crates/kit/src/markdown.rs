//! Agent Markdown as every client draws it: blocks, whose text is styled runs with their links
//! already checked. `lines.rs` readies the text for the parser (CommonMark, with GitHub's tables,
//! strikethrough, task lists and callouts), `half_typed.rs` settles what a streaming reply has not
//! finished typing, `read.rs` builds the blocks, and `inline.rs` holds the runs and the links.
//! Cases: `fixtures/kit/markdown.json`.
use crate::text::trim_spaces;
use serde::Serialize;

mod escape;
mod file;
mod half_typed;
mod inline;
mod lines;
mod read;
#[cfg(test)]
mod tests;

pub use inline::{TextRun, inline, link_opens, link_target, linked};
use lines::Fence;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum Block {
    Heading {
        level: u32,
        runs: Vec<TextRun>,
    },
    Paragraph {
        runs: Vec<TextRun>,
    },
    Code {
        #[serde(skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        text: String,
    },
    Quote {
        #[serde(skip_serializing_if = "Option::is_none")]
        callout: Option<Callout>,
        blocks: Vec<Block>,
    },
    /// Items with no blank line between them; after one, a new list goes on.
    List {
        items: Vec<BlockItem>,
        /// It goes on from the list before it, parted only where a collapsed message is cut
        /// (`excerpt::rendered`): drawn as close as one item to the next.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        joined: bool,
    },
    Table {
        header: Vec<Vec<TextRun>>,
        rows: Vec<Vec<Vec<TextRun>>>,
    },
    Rule,
    /// A tool call, as a terminal agent shows it.
    Tool {
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// `detail` is the call's own description, in words, not what it was given.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        described: bool,
    },
}

/// One tool call's line as its tool's name and what it says of the call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ToolCallParts {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// `detail` is the call's own description, in words, not what it was given.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub described: bool,
}

/// What a quote that starts with `[!NOTE]` and the like is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum Callout {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

/// One list item: `•`, `3.`, or empty for a checkbox.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct BlockItem {
    pub marker: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    pub blocks: Vec<Block>,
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

/// The kind of a tool by its name, as each harness names its tools.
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

/// One tool-call line, `⏺ Bash(cargo test)` or `⏺ Bash “Run the tests”`, as its parts.
pub fn tool_call(line: &str) -> Option<ToolCallParts> {
    match tool(trim_spaces(line))? {
        Block::Tool {
            name,
            detail,
            described,
        } => Some(ToolCallParts {
            name,
            detail,
            described,
        }),
        _ => None,
    }
}

/// The newest tool call in a text, for a line that has nothing else to say.
pub fn last_tool_call(text: &str) -> Option<ToolCallParts> {
    text.lines().rev().find_map(tool_call)
}

/// A tool call as words, without the line's mark: `Bash(cargo test)` or `Bash “Run the tests”`.
pub fn tool_text(name: &str, detail: Option<&str>, described: bool) -> String {
    match detail {
        Some(detail) if described => format!("{name} “{detail}”"),
        Some(detail) => format!("{name}({detail})"),
        None => name.to_owned(),
    }
}

fn tool(line: &str) -> Option<Block> {
    let rest = line.strip_prefix("⏺ ")?;
    if let Some((name, words)) = rest.split_once(" “")
        && let Some(words) = words.strip_suffix('”')
        && !(name.is_empty() || name.contains([' ', '(']))
    {
        return Some(Block::Tool {
            name: name.to_owned(),
            detail: Some(words.to_owned()),
            described: true,
        });
    }
    let Some(open) = rest.find('(').filter(|_| rest.ends_with(')')) else {
        return (!rest.is_empty() && !rest.contains(' ')).then(|| Block::Tool {
            name: rest.to_owned(),
            detail: None,
            described: false,
        });
    };
    let name = &rest[..open];
    if name.is_empty() || name.contains(' ') {
        return None;
    }
    Some(Block::Tool {
        name: name.to_owned(),
        detail: Some(rest[open + 1..rest.len() - 1].to_owned()),
        described: false,
    })
}

/// The blocks of a message's Markdown.
pub fn blocks(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut pieces = lines::pieces(text).into_iter().peekable();
    while let Some(piece) = pieces.next() {
        match piece {
            lines::Piece::Text(text) if pieces.peek().is_none() => {
                read::typed_blocks(&text, &mut out);
            }
            lines::Piece::Text(text) => read::blocks(&text, &mut out),
            lines::Piece::Tool(block) => out.push(block),
        }
    }
    out
}

/// A text cut at its tool-call lines: each stretch of other lines (blank lines at its edges
/// dropped) as `Err(text)`, each tool line as `Ok(line)`. Lines in a code fence are text.
pub fn split_tool_lines(text: &str) -> Vec<Result<String, String>> {
    let mut out: Vec<Result<String, String>> = Vec::new();
    let mut run: Vec<&str> = Vec::new();
    let mut fence: Option<Fence> = None;
    let flush = |run: &mut Vec<&str>, out: &mut Vec<Result<String, String>>| {
        let joined = run.join("\n");
        run.clear();
        let joined = joined.trim_matches(['\n', '\r', ' ', '\t']);
        if !joined.is_empty() {
            out.push(Err(joined.to_owned()));
        }
    };
    for line in text.split('\n') {
        let trimmed = trim_spaces(line.trim_end_matches('\r'));
        if let Some(open) = &fence {
            if open.closes(trimmed) {
                fence = None;
            }
            run.push(line);
            continue;
        }
        fence = Fence::opens(trimmed);
        if fence.is_some() {
            run.push(line);
            continue;
        }
        if tool(trimmed).is_some() {
            flush(&mut run, &mut out);
            out.push(Ok(trimmed.to_owned()));
            continue;
        }
        run.push(line);
    }
    flush(&mut run, &mut out);
    out
}

/// The text without its tool-call lines (`⏺ Bash(cargo test)`), as a device
/// that hides tool calls shows it: blank lines they leave collapse, code is
/// kept as written, and text with no tool line comes back unchanged. Empty
/// when only tool calls were there.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn without_tool_calls(text: &str) -> String {
    if !text.contains("⏺ ") {
        return text.to_owned();
    }
    let mut kept: Vec<&str> = Vec::new();
    let mut fence: Option<Fence> = None;
    let mut removed = false;
    for line in text.split('\n') {
        let trimmed = trim_spaces(line.trim_end_matches('\r'));
        if let Some(open) = &fence {
            if open.closes(trimmed) {
                fence = None;
            }
            kept.push(line);
            continue;
        }
        fence = Fence::opens(trimmed);
        if fence.is_some() {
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
