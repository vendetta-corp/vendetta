//! `vendetta://conversation/…` links in agent Markdown: found for the app's
//! `refs`, and rewritten for chat services, which cannot open them.

use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use std::{borrow::Cow, collections::HashSet, ops::Range};
use vendetta_protocol::reference::{self, Reference};

/// Each reference in the text, as written and parsed, in order and without
/// repeats: Markdown link targets and bare links, never inside code.
pub(crate) fn find(text: &str) -> Vec<(String, Reference)> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    walk(text, |spot| {
        let link = match spot {
            Spot::Link { target, .. } => target,
            Spot::Bare { range } => &text[range],
        };
        if let Some(parsed) = reference::parse(link)
            && seen.insert(link.to_owned())
        {
            found.push((link.to_owned(), parsed));
        }
    });
    found
}

/// The text with each reference pointed at what `resolve` returns for it: a
/// Markdown link keeps its label, and a bare link becomes an autolink. One
/// `resolve` leaves unresolved shows a Markdown link's label alone and a bare
/// link as written.
pub(crate) fn rewrite(
    text: &str,
    mut resolve: impl FnMut(&Reference) -> Option<String>,
) -> Cow<'_, str> {
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    walk(text, |spot| match spot {
        Spot::Link {
            range,
            target,
            target_at,
            label,
        } => {
            let Some(parsed) = reference::parse(target) else {
                return;
            };
            match (resolve(&parsed), target_at, label) {
                (Some(url), Some(at), _) => edits.push((at..at + target.len(), url)),
                (None, _, Some(label)) => edits.push((range, text[label].to_owned())),
                _ => {}
            }
        }
        Spot::Bare { range } => {
            if let Some(url) =
                reference::parse(&text[range.clone()]).and_then(|parsed| resolve(&parsed))
            {
                edits.push((range, format!("<{url}>")));
            }
        }
    });
    if edits.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (range, replacement) in edits {
        if range.start < at {
            continue;
        }
        out.push_str(&text[at..range.start]);
        out.push_str(&replacement);
        at = range.end;
    }
    out.push_str(&text[at..]);
    Cow::Owned(out)
}

/// The text with `[change](LINK)` after each link to one of `changes`' pull
/// requests, `(pull request URL, change link)`: a Markdown link's target or a
/// bare URL, outside code, compared without a trailing `/`, `/files`,
/// `/commits`, `/checks`, query, or fragment. A change the text links already
/// is left alone.
pub(crate) fn with_changes<'t>(text: &'t str, changes: &[(String, String)]) -> Cow<'t, str> {
    let wanted: Vec<(String, &str)> = changes
        .iter()
        .filter(|(_, change)| !text.contains(change.as_str()))
        .filter_map(|(pull, change)| Some((pull_key(pull)?, change.as_str())))
        .collect();
    if wanted.is_empty() || !text.contains("://") {
        return Cow::Borrowed(text);
    }
    let mut inserts: Vec<(usize, &str)> = Vec::new();
    let mut matched = |url: &str, end: usize| {
        if let Some(key) = pull_key(url)
            && let Some((_, change)) = wanted.iter().find(|(pull, _)| *pull == key)
            && !inserts.iter().any(|(_, seen)| seen == change)
        {
            inserts.push((end, change));
        }
    };
    let mut code = 0usize;
    let mut links = 0usize;
    for (event, range) in Parser::new(text).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => code += 1,
            Event::End(TagEnd::CodeBlock) => code = code.saturating_sub(1),
            Event::Start(Tag::Link { dest_url, .. }) => {
                links += 1;
                if code == 0 {
                    matched(&dest_url, range.end);
                }
            }
            Event::End(TagEnd::Link) => links = links.saturating_sub(1),
            Event::Text(_) if code == 0 && links == 0 => {
                let source = &text[range.clone()];
                let mut from = 0;
                while let Some(at) = source[from..].find("https://").map(|at| from + at) {
                    let tail = &source[at..];
                    let end = tail
                        .find(|c: char| c.is_whitespace() || "<>()[]\"'`".contains(c))
                        .unwrap_or(tail.len());
                    let url = tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
                    matched(url, range.start + at + url.len());
                    from = at + end.max(1);
                }
            }
            _ => {}
        }
    }
    if inserts.is_empty() {
        return Cow::Borrowed(text);
    }
    inserts.sort_by_key(|(at, _)| *at);
    let mut out = String::with_capacity(text.len() + inserts.len() * 64);
    let mut at = 0;
    for (end, change) in inserts {
        out.push_str(&text[at..end]);
        out.push_str(&format!(" ([change]({change}))"));
        at = end;
    }
    out.push_str(&text[at..]);
    Cow::Owned(out)
}

/// A pull request URL as compared: lowercase, without what only picks a tab.
fn pull_key(url: &str) -> Option<String> {
    let url = url.split(['#', '?']).next()?.trim_end_matches('/');
    let url = ["/files", "/commits", "/checks"]
        .iter()
        .find_map(|tab| url.strip_suffix(tab))
        .unwrap_or(url);
    url.starts_with("https://")
        .then(|| url.trim_end_matches('/').to_ascii_lowercase())
}

enum Spot<'a> {
    /// A Markdown link: its whole source, its target, where the target is
    /// written in the source, and its label's source, when they can be told.
    Link {
        range: Range<usize>,
        target: &'a str,
        target_at: Option<usize>,
        label: Option<Range<usize>>,
    },
    /// A bare reference link in text.
    Bare { range: Range<usize> },
}

/// Visits each link, and each bare `vendetta://` token outside links and
/// code, in source order.
fn walk(text: &str, mut visit: impl FnMut(Spot<'_>)) {
    let mut code = 0usize;
    let mut links = 0usize;
    for (event, range) in Parser::new(text).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => code += 1,
            Event::End(TagEnd::CodeBlock) => code = code.saturating_sub(1),
            Event::Start(Tag::Link { dest_url, .. }) => {
                links += 1;
                if code > 0 || !dest_url.contains("://") {
                    continue;
                }
                let source = &text[range.clone()];
                // An inline link's target is written last: `[label](target)`.
                let target_at = source.rfind(dest_url.as_ref());
                let label = target_at.and_then(|at| {
                    let close = source[..at].rfind("](")?;
                    source
                        .starts_with('[')
                        .then(|| range.start + 1..range.start + close)
                });
                visit(Spot::Link {
                    range: range.clone(),
                    target: &dest_url,
                    target_at: target_at.map(|at| range.start + at),
                    label,
                });
            }
            Event::End(TagEnd::Link) => links = links.saturating_sub(1),
            Event::Text(_) if code == 0 && links == 0 => {
                for bare in bare(text, range) {
                    visit(Spot::Bare { range: bare });
                }
            }
            _ => {}
        }
    }
}

/// The bare `vendetta://` tokens in a span of the source.
fn bare(text: &str, span: Range<usize>) -> Vec<Range<usize>> {
    const SCHEME: &str = "vendetta://";
    let source = &text[span.clone()];
    let lower = source.to_ascii_lowercase();
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = lower[from..].find(SCHEME).map(|at| from + at) {
        let tail = &source[at..];
        let end = tail
            .find(|c: char| c.is_whitespace() || "<>()[]\"'`".contains(c))
            .unwrap_or(tail.len());
        // Sentence punctuation after a link is not part of it.
        let token = tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        found.push(span.start + at..span.start + at + token.len());
        from = at + end.max(SCHEME.len());
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef";
    const ANCHOR: &str = "fedcba9876543210";

    fn chat() -> String {
        reference::link(HASH, None)
    }

    fn reply() -> String {
        reference::link(HASH, Some(ANCHOR))
    }

    #[test]
    fn a_pull_request_link_gets_its_change_link_after_it() {
        let changes = [(
            "https://github.com/me/app/pull/7".to_owned(),
            "vendetta://page/diff/change-ab".to_owned(),
        )];
        let text = "Opened [PR 7](https://github.com/me/app/pull/7/files) and \
                    https://github.com/me/app/pull/7. `https://github.com/me/app/pull/7` \
                    https://github.com/me/app/pull/8";
        assert_eq!(
            with_changes(text, &changes),
            "Opened [PR 7](https://github.com/me/app/pull/7/files) ([change](vendetta://page/diff/change-ab)) and \
             https://github.com/me/app/pull/7. `https://github.com/me/app/pull/7` \
             https://github.com/me/app/pull/8"
        );
        let bare = "See https://GitHub.com/me/app/pull/7/, done.";
        assert_eq!(
            with_changes(bare, &changes),
            "See https://GitHub.com/me/app/pull/7/ ([change](vendetta://page/diff/change-ab)), done."
        );
        // A text that links the change already, or no pull request, is unchanged.
        let linked =
            "PR https://github.com/me/app/pull/7, [change](vendetta://page/diff/change-ab)";
        assert!(matches!(with_changes(linked, &changes), Cow::Borrowed(_)));
        assert!(matches!(
            with_changes("no links", &changes),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn references_come_from_links_and_bare_text_once_never_from_code() {
        let text = format!(
            "See [the fix]({}) and {}. Again [here]({}).\n\n`{}`\n\n```\n{}\n```\n\
             [web](https://example.com) vendetta://pair?x=1 <{}>",
            reply(),
            chat(),
            reply(),
            "vendetta://conversation/ffffffffffffffffffffffffffffffff",
            "vendetta://conversation/eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            chat(),
        );
        let found = find(&text);
        assert_eq!(
            found
                .iter()
                .map(|(link, _)| link.as_str())
                .collect::<Vec<_>>(),
            [reply(), chat()]
        );
        assert_eq!(found[0].1.anchor.as_deref(), Some(ANCHOR));
        assert_eq!(found[1].1.anchor, None);
    }

    #[test]
    fn a_rewrite_points_links_where_they_resolve_and_keeps_labels_otherwise() {
        let text = format!(
            "Done: [**Login** fix]({}), see {}. `{}` [web](https://example.com)",
            reply(),
            chat(),
            chat(),
        );
        let resolved = rewrite(&text, |reference| {
            Some(match &reference.anchor {
                Some(anchor) => format!("https://chat/{anchor}"),
                None => "https://chat/".to_owned(),
            })
        });
        assert_eq!(
            resolved,
            format!(
                "Done: [**Login** fix](https://chat/{ANCHOR}), see <https://chat/>. `{}` \
                 [web](https://example.com)",
                chat()
            )
        );
        let unresolved = rewrite(&text, |_| None);
        assert_eq!(
            unresolved,
            format!(
                "Done: **Login** fix, see {}. `{}` [web](https://example.com)",
                chat(),
                chat()
            )
        );
        let plain = "Nothing to see [here](https://example.com).";
        assert!(matches!(rewrite(plain, |_| None), Cow::Borrowed(_)));
    }

    #[test]
    fn an_autolink_keeps_its_brackets_and_an_unresolved_one_stays() {
        let text = format!("Open <{}> now.", chat());
        assert_eq!(
            rewrite(&text, |_| Some("https://x/".into())),
            "Open <https://x/> now."
        );
        assert_eq!(rewrite(&text, |_| None), text);
    }
}
