//! The control socket's schema (`vendetta_protocol::schema`) lists every
//! method the worker serves, and no method it does not.

use super::METHODS;
use std::collections::BTreeSet;
use vendetta_protocol::schema;

/// The method names a `match` on a method's name answers: the quoted heads of
/// its arms, one level inside the line that opens it.
fn arms<'a>(source: &'a str, opener: &str) -> BTreeSet<&'a str> {
    let mut names = BTreeSet::new();
    let mut lines = source.lines();
    while let Some(line) = lines.by_ref().find(|line| line.contains(opener)) {
        let indent = line.len() - line.trim_start().len();
        for arm in lines.by_ref() {
            let depth = arm.len() - arm.trim_start().len();
            let text = arm.trim_start();
            if text.is_empty() {
                continue;
            }
            if depth <= indent && text.starts_with('}') {
                break;
            }
            if depth != indent + 4 || !text.starts_with('"') {
                continue;
            }
            let head = text.split("=>").next().unwrap_or_default();
            let head = head.split(" if ").next().unwrap_or_default();
            names.extend(head.split('"').skip(1).step_by(2));
        }
    }
    names
}

/// The names in a `const METHODS: &[&str]` list.
fn listed(source: &str) -> BTreeSet<&str> {
    let start = source
        .find("const METHODS: &[&str] = &[")
        .expect("a METHODS list");
    let list = &source[start..];
    let list = &list[..list.find("];").unwrap()];
    list.split('"').skip(1).step_by(2).collect()
}

/// A routing function's own arms: from `opener` to its end.
fn route<'a>(source: &'a str, opener: &str) -> &'a str {
    let start = source.find(opener).expect("a route function");
    let body = &source[start..];
    &body[..body.find("\n}\n").unwrap_or(body.len())]
}

fn served() -> BTreeSet<&'static str> {
    let mut served: BTreeSet<&str> = METHODS
        .iter()
        .flat_map(|methods| methods.iter())
        .map(|(name, _)| *name)
        .collect();
    let session_source = include_str!("../server/session.rs");
    served.extend(arms(session_source, "let result = match method.as_str() {"));
    served.extend(arms(
        session_source,
        "ControlFlow::Continue(params) => match method {",
    ));
    served.extend(arms(
        include_str!("../server/dispatch.rs"),
        "let result = match method {",
    ));
    for source in [
        route(
            include_str!("../../../crates/people/src/people/peers/route.rs"),
            "pub fn route",
        ),
        route(
            include_str!("../../../crates/people/src/people/sandboxes/route/mod.rs"),
            "fn routed",
        ),
        route(include_str!("../../worker/fleet.rs"), "pub fn route"),
    ] {
        served.extend(arms(source, "match name {"));
    }
    served.extend(listed(include_str!(
        "../../../crates/people/src/people/admin/mod.rs"
    )));
    served.extend(listed(include_str!(
        "../../../crates/people/src/people/sharing/mod.rs"
    )));
    // Arms the server matches by constant or by prefix.
    served.insert(vendetta_people::people::remote_services::METHOD);
    served.extend(
        schema::methods()
            .into_iter()
            .filter(|name| vendetta_secrets::methods::serves(name)),
    );
    served
}

#[test]
fn the_schema_lists_every_served_method() {
    let served = served();
    assert!(served.len() > 200, "found only {} methods", served.len());
    let listed: BTreeSet<&str> = schema::methods().into_iter().collect();
    let missing: Vec<_> = served.difference(&listed).collect();
    assert!(
        missing.is_empty(),
        "served but not in vendetta_protocol::schema (type it in its vendetta_protocol::rpc group): {missing:?}"
    );
    let stale: Vec<_> = listed.difference(&served).collect();
    assert!(
        stale.is_empty(),
        "in vendetta_protocol::schema but not served: {stale:?}"
    );
}

#[test]
fn arms_reads_only_the_match_it_names() {
    let source = r#"
fn f(method: &str) {
    match method {
        "a" | "b" => 1,
        "c" if ready => {
            match inner {
                "nested" => 2,
            }
        }
        other => 3,
    }
    match other {
        "not" => 4,
    }
}
"#;
    let names: Vec<_> = arms(source, "match method {").into_iter().collect();
    assert_eq!(names, ["a", "b", "c"]);
}
