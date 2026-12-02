//! The Overview's Resources card (docs/dev/plugin-ui-resources.md, "The
//! Overview card"): a `Hosts` row in the strip and a notice per warning, from
//! the `resources` service's `summary`, when that plugin runs.

use serde_json::{Value, json};

/// Where the row and the notices go: the Resources plugin's page.
fn open() -> Value {
    json!({"navigate": {"plugin_page": {"plugin": "resources", "page": "resources"}}})
}

fn percent(value: &Value) -> Option<String> {
    value
        .as_f64()
        .map(|v| format!("{}%", (v.clamp(0.0, 10.0) * 100.0).round() as u64))
}

/// A host's spans: its name, then its figures or its state.
fn spans(host: &Value) -> Vec<Value> {
    let name = host["name"].as_str().unwrap_or_default();
    let warns = host["warnings"].as_array().is_some_and(|w| !w.is_empty());
    let mut name_span = json!({"text": name});
    if warns {
        name_span["tone"] = json!("ask");
    }
    let figures = match host["state"].as_str().unwrap_or_default() {
        "live" => [("CPU", "cpu"), ("RAM", "memory"), ("Disk", "disk")]
            .iter()
            .filter_map(|(label, field)| Some(format!("{label} {}", percent(&host[*field])?)))
            .collect::<Vec<_>>()
            .join(" · "),
        "measuring" => "Measuring…".into(),
        "unreachable" => "Unreachable".into(),
        "unsupported" => "Not supported".into(),
        _ => "Off".into(),
    };
    let mut figures = json!({"text": figures, "mono": true});
    if warns {
        figures["tone"] = json!("ask");
    } else {
        figures["faint"] = json!(true);
    }
    vec![name_span, figures]
}

/// The summary as the card words it, whole percents only, so a figure that
/// moves by less than the card shows does not rebuild the Overview.
pub fn shown(summary: Value) -> Value {
    let mut summary = summary;
    for host in summary["hosts"].as_array_mut().into_iter().flatten() {
        for field in ["cpu", "memory", "disk"] {
            if let Some(value) = host[field].as_f64() {
                host[field] = json!((value * 100.0).round() / 100.0);
            }
        }
    }
    summary
}

/// Adds the card and the warnings to a built Overview page.
pub fn add(page: &mut Value, summary: &Value) {
    let Some(hosts) = summary["hosts"].as_array().filter(|h| !h.is_empty()) else {
        return;
    };
    let nodes = &mut page["nodes"];
    let row_spans: Vec<Value> = hosts.iter().flat_map(spans).collect();
    nodes["strip:resources"] = json!({"kind": "row", "kicker": "Hosts", "label": "Resources",
        "spans": row_spans, "on": open()});
    if let Some(children) = nodes["strip"]["children"].as_array_mut() {
        // Before the usage summary, after what comes up.
        let at = children
            .iter()
            .position(|c| c == "usage")
            .unwrap_or(children.len());
        children.insert(at, json!("strip:resources"));
    }
    let mut keys = Vec::new();
    for host in hosts {
        let name = host["name"].as_str().unwrap_or_default();
        for warning in host["warnings"].as_array().into_iter().flatten() {
            let kind = warning["kind"].as_str().unwrap_or_default();
            let key = format!("notice:resources:{name}:{kind}");
            if key.len() > 200 {
                continue;
            }
            nodes[&key] = json!({"kind": "notice", "kicker": name, "tone": "ask",
                "text": warning["text"], "on": open()});
            keys.push(json!(key));
        }
    }
    if let Some(children) = nodes["notices"]["children"].as_array_mut() {
        // The sandbox's warnings first: they explain what else goes wrong.
        children.splice(0..0, keys);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_join_the_strip_and_their_warnings_lead_the_notices() {
        let mut page = json!({"nodes": {
            "strip": {"kind": "stack", "children": ["strip:next", "strip:today", "usage"]},
            "notices": {"kind": "list", "children": ["notice:file:/p"]},
        }});
        let summary = json!({"hosts": [
            {"name": "arch", "state": "live", "cpu": 0.34, "memory": 0.61, "disk": 0.972,
             "warnings": [{"kind": "disk", "text": "27.2 GiB free on /"}]},
            {"name": "edge", "state": "live", "cpu": 0.08, "memory": 0.42, "disk": 0.25, "warnings": []},
            {"name": "studio", "state": "unreachable"},
        ]});
        add(&mut page, &summary);
        let nodes = &page["nodes"];
        assert_eq!(
            nodes["strip"]["children"],
            json!(["strip:next", "strip:today", "strip:resources", "usage"])
        );
        let row = &nodes["strip:resources"];
        assert_eq!(row["kicker"], "Hosts");
        assert_eq!(row["on"]["navigate"]["plugin_page"]["plugin"], "resources");
        assert_eq!(row["spans"][0], json!({"text": "arch", "tone": "ask"}));
        assert_eq!(row["spans"][1]["text"], "CPU 34% · RAM 61% · Disk 97%");
        assert_eq!(row["spans"][3]["faint"], true);
        assert_eq!(row["spans"][5]["text"], "Unreachable");
        assert_eq!(
            nodes["notices"]["children"],
            json!(["notice:resources:arch:disk", "notice:file:/p"])
        );
        assert_eq!(
            nodes["notice:resources:arch:disk"]["text"],
            "27.2 GiB free on /"
        );

        let a = shown(json!({"hosts": [{"cpu": 0.3412}]}));
        assert_eq!(a, shown(json!({"hosts": [{"cpu": 0.3449}]})));
        assert_eq!(a["hosts"][0]["cpu"], 0.34);

        let mut untouched = page.clone();
        add(&mut untouched, &json!({}));
        assert_eq!(untouched, page);
    }
}
