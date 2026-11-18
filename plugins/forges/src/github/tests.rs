use super::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
};

type Route = (&'static str, u16, Option<&'static str>, String);

/// A loopback stand-in for GitHub's API: answers with the first route whose
/// path prefix matches (a 304 when asked with its ETag), and records each
/// request's path, its `If-None-Match`, and whether it had the token.
fn stand_in(routes: Vec<Route>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
            let (mut inm, mut auth) = (None, false);
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                let lower = header.trim().to_ascii_lowercase();
                if lower.is_empty() {
                    break;
                }
                if let Some(tag) = lower.strip_prefix("if-none-match: ") {
                    inm = Some(tag.to_owned());
                }
                auth |= lower == "authorization: bearer tok";
            }
            log.lock().unwrap().push(format!(
                "{path}{}{}",
                inm.as_deref()
                    .map(|tag| format!(" if-none-match={tag}"))
                    .unwrap_or_default(),
                if auth { "" } else { " NOAUTH" }
            ));
            let route = routes.iter().find(|(prefix, ..)| path.starts_with(prefix));
            let (status, etag, body) = match route {
                Some((_, _, Some(etag), _)) if inm.as_deref() == Some(etag) => {
                    (304, Some(*etag), String::new())
                }
                Some((_, status, etag, body)) => (*status, *etag, body.clone()),
                None => (404, None, "{}".into()),
            };
            let mut response = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            if let Some(etag) = etag {
                response += &format!("ETag: {etag}\r\n");
            }
            response += "\r\n";
            response += &body;
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (base, seen)
}

fn github(base: &str) -> Github {
    let api = Api::new(base, Box::new(|| Ok("tok".to_owned()))).unwrap();
    Github::new("github.com".into(), api)
}

fn repo() -> RepoId {
    RepoId {
        host: "github.com".into(),
        path: "ana/app".into(),
    }
}

fn issue(number: u64, state: &str, pull: Option<Value>) -> Value {
    let mut value = json!({"number": number, "state": state, "title": format!("T{number}"),
        "user": {"login": "ana"}, "assignees": [{"login": "me"}], "labels": [{"name": "bug"}],
        "html_url": format!("https://github.com/ana/app/issues/{number}"),
        "updated_at": format!("2026-11-{:02}T10:00:00Z", number.min(28))});
    if let Some(pull) = pull {
        value["pull_request"] = pull;
        value["draft"] = json!(true);
    }
    value
}

const QUERY: ListQuery = ListQuery {
    closed_since_ms: 1_700_000_000_000,
    limit: 100,
};
const OPEN: &str = "/repos/ana/app/issues?sort=updated&direction=desc&per_page=100&state=open";
const CLOSED: &str = "/repos/ana/app/issues?sort=updated&direction=desc&per_page=100&state=closed";

#[test]
fn issues_and_pulls_are_read_and_unchanged_ones_cost_a_304() {
    let open = json!([
        issue(3, "open", None),
        issue(4, "open", Some(json!({"merged_at": null})))
    ]);
    let closed = json!([
        issue(
            1,
            "closed",
            Some(json!({"merged_at": "2026-11-01T00:00:00Z"}))
        ),
        issue(2, "closed", None),
        issue(3, "closed", None),
    ]);
    let (base, seen) = stand_in(vec![
        ("/user", 200, None, r#"{"login":"me"}"#.into()),
        (OPEN, 200, Some("\"o1\""), open.to_string()),
        (CLOSED, 200, Some("\"c1\""), closed.to_string()),
    ]);
    let mut forge = github(&base);
    assert_eq!(forge.account(), Ok("me".into()));
    let Listing::Items { items, etag } = forge.list(&repo(), &QUERY, None).unwrap() else {
        panic!("items")
    };
    let number = |n: u64| items.iter().find(|item| item.number == n).unwrap();
    assert_eq!(
        (number(3).kind, number(3).state),
        (ItemKind::Issue, ItemState::Open)
    );
    assert_eq!(
        (number(4).kind, number(4).draft, number(4).state),
        (ItemKind::Pull, true, ItemState::Open)
    );
    assert_eq!(number(1).state, ItemState::Merged);
    assert_eq!(number(2).state, ItemState::Closed);
    assert_eq!(
        items.iter().filter(|item| item.number == 3).count(),
        1,
        "open wins"
    );
    assert_eq!(number(3).assignees, ["me"]);
    assert_eq!(number(3).labels, ["bug"]);
    assert!(items.iter().all(|item| item.forge == ForgeKind::Github));

    assert_eq!(
        forge.list(&repo(), &QUERY, etag.as_deref()),
        Ok(Listing::NotModified)
    );
    let seen = seen.lock().unwrap();
    assert!(seen.iter().all(|line| !line.contains("NOAUTH")), "{seen:?}");
    assert!(seen[1].ends_with("state=open&page=1"), "{seen:?}");
    assert!(
        seen[2].contains("state=closed&since=2023-11-14T00:00:00Z&page=1"),
        "{seen:?}"
    );
    assert!(seen[3].ends_with("if-none-match=\"o1\""), "{seen:?}");
    assert!(seen[4].ends_with("if-none-match=\"c1\""), "{seen:?}");
}

#[test]
fn a_missing_repo_says_so() {
    let (base, _) = stand_in(vec![("/repos/ana/gone", 404, None, "{}".into())]);
    let mut forge = github(&base);
    let gone = RepoId {
        host: "github.com".into(),
        path: "ana/gone".into(),
    };
    assert_eq!(forge.list(&gone, &QUERY, None), Err(ForgeError::NotFound));
}

#[test]
fn issues_become_items_with_links_and_labels_of_either_shape() {
    let value = json!({"number": 7, "state": "closed", "title": "T", "user": null,
        "labels": ["plain", {"name": "named"}], "html_url": "http://evil/7",
        "updated_at": "2026-11-18T10:00:00Z", "draft": true});
    let issue: Issue = serde_json::from_value(value).unwrap();
    let item = issue.item(&repo()).unwrap();
    assert_eq!(item.labels, ["plain", "named"]);
    assert_eq!(
        item.url, "https://github.com/ana/app/issues/7",
        "only https links are kept"
    );
    assert!(!item.draft, "an issue is never a draft");
    assert_eq!(
        (item.kind, item.state, item.author.as_str()),
        (ItemKind::Issue, ItemState::Closed, "")
    );
    let pull: Issue = serde_json::from_value(json!({"number": 8, "state": "closed",
        "html_url": "", "updated_at": "2026-11-18T10:00:00Z",
        "pull_request": {"merged_at": null}}))
    .unwrap();
    let pull = pull.item(&repo()).unwrap();
    assert_eq!(
        (pull.state, pull.url.as_str()),
        (ItemState::Closed, "https://github.com/ana/app/pull/8")
    );
    let undated: Issue = serde_json::from_value(json!({"number": 9, "state": "open"})).unwrap();
    assert!(undated.item(&repo()).is_none());
}

#[test]
fn each_kind_gets_its_own_limit() {
    let item = |number: u64, kind: ItemKind, state: ItemState| Item {
        forge: ForgeKind::Github,
        repo: repo(),
        number,
        kind,
        state,
        title: String::new(),
        author: String::new(),
        assignees: vec![],
        labels: vec![],
        url: String::new(),
        updated_ms: 2_000_000_000_000 - number,
        draft: false,
        status: None,
    };
    let open: Vec<Item> = (1..=5)
        .map(|n| item(n, ItemKind::Issue, ItemState::Open))
        .collect();
    let closed = vec![item(10, ItemKind::Pull, ItemState::Merged)];
    let query = ListQuery {
        closed_since_ms: 0,
        limit: 3,
    };
    let items = split(open, closed, &query);
    let count = |kind| items.iter().filter(|item| item.kind == kind).count();
    assert_eq!((count(ItemKind::Issue), count(ItemKind::Pull)), (3, 1));
}

#[test]
fn the_pulls_query_answers_ci_review_and_reviewers() {
    let data = json!({"repository": {"pullRequests": {"nodes": [
        {"number": 4, "reviewDecision": "CHANGES_REQUESTED",
         "reviewRequests": {"nodes": [{"requestedReviewer": {"login": "me"}},
                                      {"requestedReviewer": {}}]},
         "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]}},
        {"number": 5, "reviewDecision": "APPROVED", "reviewRequests": {"nodes": []},
         "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "SUCCESS"}}}]}},
        {"number": 6, "reviewDecision": null, "reviewRequests": {"nodes": []},
         "commits": {"nodes": [{"commit": {"statusCheckRollup": null}}]}},
        {"number": 7, "reviewDecision": "REVIEW_REQUIRED",
         "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "EXPECTED"}}}]}}
    ]}}});
    let statuses = statuses(&data);
    let status = |n: u64| statuses[&n].clone();
    assert_eq!(
        status(4),
        PullStatus {
            checks: Some(Checks::Failed),
            review: Some(Review::ChangesRequested),
            reviewers: vec!["me".into()],
        }
    );
    assert_eq!(
        (status(5).checks, status(5).review),
        (Some(Checks::Passed), Some(Review::Approved))
    );
    assert_eq!(status(6), PullStatus::default());
    assert_eq!(
        (status(7).checks, status(7).review),
        (Some(Checks::Pending), Some(Review::Required))
    );
}

#[test]
fn a_detail_reads_the_last_comment_pages() {
    assert_eq!(comment_pages(1), [1]);
    assert_eq!(comment_pages(100), [1]);
    assert_eq!(comment_pages(105), [1, 2]);
    assert_eq!(comment_pages(250), [3]);
    let note = |n: usize| {
        json!({"user": {"login": format!("u{n}")}, "body": format!("c{n}"),
            "created_at": format!("2026-11-01T{:02}:{:02}:00Z", n / 60, n % 60)})
    };
    let first: Vec<Value> = (0..100).map(note).collect();
    let second: Vec<Value> = (100..105).map(note).collect();
    let path = "/repos/ana/app/issues/5";
    let (base, seen) = stand_in(vec![
        (
            "/repos/ana/app/issues/5/comments?per_page=100&page=1",
            200,
            None,
            Value::from(first).to_string(),
        ),
        (
            "/repos/ana/app/issues/5/comments?per_page=100&page=2",
            200,
            None,
            Value::from(second).to_string(),
        ),
        (
            path,
            200,
            None,
            json!({"number": 5, "body": "<!-- hint -->\r\nIt breaks.", "comments": 105})
                .to_string(),
        ),
    ]);
    let mut forge = github(&base);
    let mut item = issue(5, "open", None);
    item["updated_at"] = json!("2026-11-05T10:00:00Z");
    let item: Issue = serde_json::from_value(item).unwrap();
    let detail = forge.detail(&item.item(&repo()).unwrap()).unwrap();
    assert_eq!(detail.body, "It breaks.");
    assert_eq!(detail.comment_count, 105);
    assert_eq!(detail.comments.len(), 20);
    assert_eq!(detail.comments[0].author, "u85");
    assert_eq!(detail.comments[19].text, "c104");
    assert_eq!(seen.lock().unwrap().len(), 3);
}
