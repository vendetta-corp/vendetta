//! A permission dialog where the chooser answers it: its call drawn the same on
//! its card, in a peek, read in full and over its Allow, and the one line that
//! says it all when one can. It is allowed only once all of it has been on screen.

use crate::chat::markdown::{code, dim, wrap};
use crate::dialog::{self, GREEN, RED};
use crate::keys::Action;
use ratatui::Frame;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::cell::Cell;
use vendetta_kit::approval::{self, AlwaysWords, ApprovalCard};
use vendetta_kit::chat_row;
use vendetta_protocol::relayed::Approval;

/// An open dialog, as an agent's card, a peek and a confirmation say it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub id: String,
    /// All it asks, when a line can say it, and whose subagent asks it.
    pub line: Option<String>,
    /// That line under the subagent's name, which stands over it.
    pub under: Option<String>,
    /// Its call; where that is `partial`, not all is known here and its terminal answers it.
    pub call: ApprovalCard,
    /// How many its agent has open, this one among them.
    pub waiting: usize,
}

impl Request {
    pub fn of(open: &Approval) -> Request {
        let wire = open.card();
        let whole = chat_row::says_all(&wire);
        Request {
            id: open.id.clone(),
            line: chat_row::asks(&wire).filter(|_| whole),
            under: chat_row::request(&wire).filter(|_| whole),
            call: approval::card(&wire, None, false),
            waiting: 1,
        }
    }

    /// What stands over its call on a card: how many wait, and whose subagent asks.
    pub fn over(&self) -> Option<String> {
        let waiting = (self.waiting > 1).then(|| format!("{} approvals", self.waiting));
        let agent = self.call.agent.as_ref();
        let maker = agent.map(|agent| format!("Subagent: {agent}"));
        let parts: Vec<_> = waiting.into_iter().chain(maker).collect();
        (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
    }
}

/// How many of an agent's approvals wait beside the one shown or answered, `left` those.
pub(crate) fn more_wait<'a>(left: impl Iterator<Item = &'a Approval>) -> Option<String> {
    let (there, here): (Vec<_>, Vec<_>) = left.partition(|open| open.terminal);
    let waits = |n: usize| if n == 1 { "waits" } else { "wait" };
    let all = here.len() + there.len();
    let approvals = if all == 1 { "approval" } else { "approvals" };
    match (here.len(), there.len()) {
        (0, 0) => None,
        (0, n) => Some(format!("{n} more {} in its terminal.", waits(n))),
        (_, 0) => Some(format!("{all} more {approvals} {}.", waits(all))),
        (_, n) => Some(format!(
            "{all} more {approvals} wait, {n} of them in its terminal."
        )),
    }
}

/// Text as it is, never read as Markdown.
fn plain(text: &str, style: Style, width: usize) -> Vec<Line<'static>> {
    let rows = |line: &str| {
        let line = Span::styled(line.replace('\t', "    "), style);
        wrap(&[line], width, Vec::new(), Vec::new())
    };
    text.split('\n').flat_map(rows).collect()
}

/// A call in its parts: the subagent that makes it, what it is for, its file, its command, an edit's lines,
/// its other arguments, and why the provider asks. A long part is folded unless
/// `opened`. The command and the arguments stand in a box each, a long line
/// going on under a mark, so nothing in one reads as part of the other.
pub(crate) fn rows(call: &ApprovalCard, opened: bool, width: usize) -> Vec<Line<'static>> {
    let more =
        |hidden: usize| (hidden > 0).then(|| Line::styled(format!("… {hidden} more lines"), dim()));
    let boxed = |whole: &str, folded: Option<&str>| {
        let text = folded.filter(|_| !opened).unwrap_or(whole);
        let mut out = code(None, text, width);
        out.extend(more(whole.split('\n').count() - text.split('\n').count()));
        out
    };
    let mut out = Vec::new();
    if let Some(agent) = &call.agent {
        out.extend(plain(&format!("Subagent: {agent}"), dim(), width));
    }
    // Whatever stands over the call names its tool.
    if call.title != call.tool {
        let bold = Style::default().add_modifier(Modifier::BOLD);
        out.extend(plain(&call.title, bold, width));
    }
    if let Some(path) = call.path.as_ref().filter(|path| **path != call.title) {
        out.extend(plain(path, dim(), width));
    }
    if let Some(plan) = &call.plan {
        out.extend(code(None, plan, width));
    }
    if let Some(code) = &call.code {
        out.extend(boxed(code, call.code_folded.as_deref()));
    }
    let changed = call.diff.len();
    let shown = changed.min(if opened {
        changed
    } else {
        call.diff_folded as usize
    });
    for line in &call.diff[..shown] {
        let style = match line.sign.as_str() {
            "+" => Style::default().fg(GREEN),
            "-" => Style::default().fg(RED),
            _ => dim(),
        };
        let text = format!("{} {}", line.sign, line.text).replace('\t', "    ");
        let rest = vec![Span::raw("  ")];
        out.extend(wrap(&[Span::styled(text, style)], width, Vec::new(), rest));
    }
    out.extend(more(changed - shown));
    if let Some(args) = &call.args {
        out.extend(boxed(args, call.args_folded.as_deref()));
    }
    if let Some(reason) = &call.reason {
        out.extend(plain(reason, dim(), width));
    }
    out
}

/// The same as text to copy, a blank line between the parts.
pub(crate) fn text(call: &ApprovalCard) -> String {
    let changed = call.diff.iter().map(|l| format!("{} {}", l.sign, l.text));
    let changed = changed.collect::<Vec<_>>().join("\n");
    let maker = call
        .agent
        .as_ref()
        .map(|agent| format!("Subagent: {agent}"));
    let parts = [
        maker.as_ref(),
        Some(&call.title),
        call.path.as_ref(),
        call.plan.as_ref(),
        call.code.as_ref(),
        Some(&changed).filter(|changed| !changed.is_empty()),
        call.args.as_ref(),
        call.reason.as_ref(),
    ];
    let parts: Vec<&str> = parts.into_iter().flatten().map(String::as_str).collect();
    parts.join("\n\n")
}

/// What the owner reads whole before a yes.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Said {
    Call(Box<ApprovalCard>),
    /// Always allow: the call and the rules pressing it saves.
    Always(Box<ApprovalCard>, AlwaysWords),
    /// A question, and what a yes applies: titles, each over its detail.
    Lines(String, Vec<(String, String)>),
}

/// The question over an Allow, all of its call beneath, or over a Confirm, all
/// it applies: it scrolls, and counts as read once its end was on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Reading {
    said: Said,
    scroll: u16,
    /// How far it scrolls and the rows it shows, as last drawn; none until then.
    drawn: Cell<Option<(u16, u16)>>,
}

impl Reading {
    pub fn new(call: &ApprovalCard) -> Reading {
        Reading::of(Said::Call(Box::new(call.clone())))
    }

    pub fn always(call: &ApprovalCard, always: &AlwaysWords) -> Reading {
        Reading::of(Said::Always(Box::new(call.clone()), always.clone()))
    }

    pub fn lines(question: String, lines: Vec<(String, String)>) -> Reading {
        Reading::of(Said::Lines(question, lines))
    }

    fn of(said: Said) -> Reading {
        Reading {
            said,
            scroll: 0,
            drawn: Cell::new(None),
        }
    }

    fn question(&self) -> String {
        match &self.said {
            Said::Lines(question, _) => dialog::one_line(question).into_owned(),
            Said::Always(_, always) => always.confirm.clone(),
            Said::Call(call) => match &call.partial {
                _ if call.plan.is_some() => "Approve this plan?".into(),
                Some(partial) => partial.confirm.clone(),
                None => format!("Allow {} once?", call.tool),
            },
        }
    }

    /// Takes a key that scrolls it.
    pub fn key(&mut self, action: Option<Action>) {
        match action {
            Some(Action::Down) => self.scroll(1),
            Some(Action::Up) => self.scroll(-1),
            Some(Action::PageDown) => self.page(true),
            Some(Action::PageUp) => self.page(false),
            _ => {}
        }
    }

    /// Draws it, `keys` saying what they do: before its end was read, and after.
    pub fn draw(&self, frame: &mut Frame, keys: impl FnOnce(bool) -> Line<'static>) {
        let all = |width: usize| {
            let mut all = Vec::new();
            match &self.said {
                Said::Lines(_, lines) => {
                    for (title, detail) in lines {
                        all.extend(plain(title, dim(), width));
                        all.extend(plain(detail, Style::default(), width));
                    }
                }
                Said::Always(call, always) => {
                    if let Some(partial) = &call.partial {
                        all.extend(plain(&partial.note, Style::default(), width));
                        all.push(Line::default());
                    }
                    all.extend(plain(&always.says, Style::default(), width));
                    all.push(Line::default());
                    all.extend(rows(call, true, width));
                }
                Said::Call(call) => {
                    if let Some(partial) = &call.partial {
                        all.extend(plain(&partial.note, Style::default(), width));
                        all.push(Line::default());
                    }
                    all.extend(rows(call, true, width));
                }
            }
            all.into()
        };
        let drawn = dialog::reading(frame, &self.question(), all, self.scroll, keys);
        self.drawn.set(Some(drawn));
    }

    pub fn scroll(&mut self, by: i32) {
        let end = self.drawn.get().map_or(0, |(end, _)| i32::from(end));
        self.scroll = i32::from(self.scroll).saturating_add(by).clamp(0, end) as u16;
    }

    /// A screen of it down or up, its last row staying.
    pub fn page(&mut self, down: bool) {
        let rows = self.drawn.get().map_or(1, |(_, rows)| rows);
        let by = i32::from(rows.saturating_sub(1).max(1));
        self.scroll(if down { by } else { -by });
    }

    /// Its end was on screen.
    pub fn read(&self) -> bool {
        self.drawn.get().is_some_and(|(end, _)| self.scroll >= end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::markdown::tests::text as said;
    use serde_json::json;

    fn request(tool: &str, full: serde_json::Value, whole: bool) -> Request {
        let open = json!({"id": "a".repeat(32), "tool": tool, "input": full, "full": full,
            "whole": whole, "reason": "Needs a word"});
        Request::of(&serde_json::from_value(open).unwrap())
    }

    #[test]
    fn a_request_says_every_part_of_its_call_as_it_is_each_by_itself() {
        let command = request(
            "Bash",
            json!({"command": "echo **hi**\n\trm x\ncwd: /tmp", "description": "Say hi", "cwd": "/etc"}),
            true,
        );
        assert_eq!(
            said(&rows(&command.call, true, 24)),
            [
                "Say hi",
                "╭──────────────────────╮",
                "│ echo **hi**          │",
                "│     rm x             │",
                "│ cwd: /tmp            │",
                "╰──────────────────────╯",
                "╭──────────────────────╮",
                "│ cwd: /etc            │",
                "╰──────────────────────╯",
                "Needs a word",
            ]
        );
        assert_eq!(command.call.partial, None);
        // In one line, a line of the command would read as an argument.
        assert_eq!(command.line, None);
        assert_eq!(
            text(&command.call),
            "Say hi\n\necho **hi**\n\trm x\ncwd: /tmp\n\ncwd: /etc\n\nNeeds a word"
        );
        let line = request("Bash", json!({"command": "rm x", "cwd": "/etc"}), true).line;
        let line = line.unwrap();
        assert!(
            line.contains("rm x") && line.contains("cwd: /etc"),
            "{line}"
        );
        // An edit's lines are to be read, never in one line; a long one is set in.
        let edit = request(
            "Edit",
            json!({"file_path": "/a.rs", "old_string": "a", "new_string": "b then a long + tail"}),
            true,
        );
        assert_eq!(
            said(&rows(&edit.call, true, 16)),
            [
                "a.rs",
                "/a.rs",
                "- a",
                "+ b then a long",
                "  + tail",
                "Needs a word"
            ]
        );
        assert_eq!(edit.line, None);
        let cut = request("Bash", json!({"command": "ls…"}), false);
        assert_eq!(cut.line, None);
        assert!(cut.call.partial.is_some());
    }

    #[test]
    fn a_plan_is_read_whole_and_no_line_says_it() {
        let steps: Vec<String> = (1..=40).map(|n| format!("- step {n}")).collect();
        let open = json!({"id": "a".repeat(32), "tool": "ExitPlanMode", "input": {},
            "plan": steps.join("\n"), "reason": null});
        let plan = Request::of(&serde_json::from_value(open).unwrap());
        assert_eq!((plan.line, plan.call.partial.clone()), (None, None));
        // Folded nowhere: it is approved for all it says.
        let shown = said(&rows(&plan.call, false, 40)).join("\n");
        assert!(steps.iter().all(|step| shown.contains(step.as_str())));
        assert_eq!(Reading::new(&plan.call).question(), "Approve this plan?");
    }

    #[test]
    fn a_padded_value_never_starts_a_row_as_an_argument() {
        let value = format!("x{}cwd: /etc", " ".repeat(19));
        let call = request("mail_send", json!({"body": value, "to": "ana"}), true).call;
        let shown = said(&rows(&call, true, 30));
        assert!(
            !shown.iter().any(|row| row.starts_with("│ cwd: /etc")),
            "{shown:?}"
        );
        assert!(
            shown
                .iter()
                .any(|row| row.starts_with("│↪") && row.contains("cwd: /etc")),
            "{shown:?}"
        );
    }

    #[test]
    fn words_longer_than_the_screen_are_read_once_their_end_was_on_it() {
        let steps: Vec<String> = (1..=30).map(|n| format!("step {n}.")).collect();
        let call = request("Bash", json!({"command": steps.join("\n")}), true).call;
        let mut reading = Reading::new(&call);
        // Nothing counts before it was drawn.
        reading.page(true);
        assert!(!reading.read());
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..steps.len() {
            let rows = crate::test_support::rows(40, 12, |frame| {
                reading.draw(frame, |read| Line::raw(if read { "Enter" } else { "More" }));
            });
            for step in &steps {
                if rows.iter().any(|row| row.contains(step.as_str())) {
                    seen.insert(step.clone());
                }
            }
            let shown = rows.join("\n");
            assert!(shown.contains("Allow Bash once?"), "{shown}");
            assert_eq!(reading.read(), shown.contains("Needs a word"), "{shown}");
            assert_eq!(reading.read(), shown.contains("Enter"), "{shown}");
            if reading.read() {
                break;
            }
            reading.page(true);
        }
        // No page passed over a line.
        assert!(reading.read() && seen.len() == steps.len(), "{seen:?}");
        reading.scroll(-1);
        assert!(!reading.read());
        reading.scroll(5);
        assert!(reading.read());
    }
}
