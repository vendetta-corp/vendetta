//! Counts and spans of time in the words both apps show, as the iOS kit says them.
use vendetta_app_wire::Harness;

/// Its first character uppercased: "max" is "Max".
pub fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `%.Nf`: rounded half to even on the binary value, as C's `printf` does.
fn fixed(value: f64, decimals: usize) -> String {
    format!("{value:.decimals$}")
}

/// A count of tokens as 950, 12.3k, 713k, or 4.5M: never more than there are.
#[cfg_attr(feature = "ffi", uniffi::export(name = "words_tokens"))]
pub fn tokens(count: i64) -> String {
    let count = count.max(0);
    for (scale, unit) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "k")] {
        if count < scale {
            continue;
        }
        // Tenths below 100 of a unit, whole units above.
        let (whole, tenth) = (count / scale, count % scale * 10 / scale);
        return if whole >= 100 || tenth == 0 {
            format!("{whole}{unit}")
        } else {
            format!("{whole}.{tenth}{unit}")
        };
    }
    count.to_string()
}

/// A file's size as the apps show it beside its name, in thousands as
/// Apple's file sizes count: "512 bytes", "12 KB", "1.5 MB", "2.25 GB".
#[cfg_attr(feature = "ffi", uniffi::export(name = "words_file_size"))]
pub fn file_size(bytes: u64) -> String {
    match bytes {
        0 => "Zero KB".to_owned(),
        1 => "1 byte".to_owned(),
        n if n < 1000 => format!("{n} bytes"),
        n if n < 999_500 => format!("{} KB", (n as f64 / 1e3).round()),
        n if n < 999_950_000 => format!("{} MB", trimmed(n as f64 / 1e6, 1)),
        n => format!("{} GB", trimmed(n as f64 / 1e9, 2)),
    }
}

/// `value` to at most `decimals` places, without trailing zeros: 1.50 is "1.5".
fn trimmed(value: f64, decimals: usize) -> String {
    let text = fixed(value, decimals);
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

/// How long until a time: "2h 14m", "3d 4h", "12m", or "now" within a minute.
#[cfg_attr(feature = "ffi", uniffi::export(name = "words_countdown"))]
pub fn countdown(at_ms: i64, now_ms: i64) -> String {
    let seconds = ((at_ms - now_ms) as f64 / 1000.0).round() as i64;
    if seconds <= 59 {
        return "now".to_owned();
    }
    let minutes = seconds / 60;
    let (days, hours) = (minutes / 1440, minutes / 60 % 24);
    if days > 0 {
        return if hours > 0 {
            format!("{days}d {hours}h")
        } else {
            format!("{days}d")
        };
    }
    if minutes >= 60 {
        return if minutes % 60 > 0 {
            format!("{}h {}m", minutes / 60, minutes % 60)
        } else {
            format!("{}h", minutes / 60)
        };
    }
    format!("{minutes}m")
}

/// One stretch of a span's words: spans from `from_ms` up to `until_ms`
/// read as `template`, its `{w}`, `{d}`, `{h}`, `{m}`, and `{s}` filled with
/// whole weeks, days, hours, minutes, and seconds, the largest first and each
/// smaller one what is left (`fill`). An app keeps a kind's stretches and
/// fills them as its clock ticks, asking the kit nothing.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct SpanShape {
    pub from_ms: i64,
    pub until_ms: Option<i64>,
    pub template: String,
}

const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const WEEK: i64 = 7 * DAY;

/// The units a template names, largest first.
pub const UNITS: [(&str, i64); 5] = [
    ("{w}", WEEK),
    ("{d}", DAY),
    ("{h}", HOUR),
    ("{m}", MINUTE),
    ("{s}", SECOND),
];

fn shapes(stretches: &[(i64, &str)]) -> Vec<SpanShape> {
    stretches
        .iter()
        .enumerate()
        .map(|(at, (from, template))| SpanShape {
            from_ms: *from,
            until_ms: stretches.get(at + 1).map(|(next, _)| *next),
            template: (*template).to_owned(),
        })
        .collect()
}

/// How long ago, briefly: "now", "5m", "3h", "2d", "1w".
pub fn ago_shapes() -> Vec<SpanShape> {
    shapes(&[
        (i64::MIN, "now"),
        (MINUTE, "{m}m"),
        (HOUR, "{h}h"),
        (DAY, "{d}d"),
        (WEEK, "{w}w"),
    ])
}

/// How long until auto-delete: days, hours under a day, minutes under an
/// hour, each rounded down, and "Deletes soon" once due.
pub fn deletes_shapes() -> Vec<SpanShape> {
    shapes(&[
        (i64::MIN, "Deletes soon"),
        (MINUTE, "Deletes in {m}m"),
        (HOUR, "Deletes in {h}h"),
        (DAY, "Deletes in {d}d"),
    ])
}

/// How long an agent's status has gone unreported, from `ago`'s stretches.
pub fn stale_shapes() -> Vec<SpanShape> {
    ago_shapes()
        .into_iter()
        .map(|shape| SpanShape {
            template: match shape.template.as_str() {
                "now" => "Status stale".to_owned(),
                span => format!("Status stale for {span}"),
            },
            ..shape
        })
        .collect()
}

/// How long something has run: "12s" in its first minute, then "20m", "1h 3m".
pub fn elapsed_shapes() -> Vec<SpanShape> {
    shapes(&[(i64::MIN, "{s}s"), (MINUTE, "{m}m"), (HOUR, "{h}h {m}m")])
}

/// How long something has run: "42s", "3m", "1h 5m".
pub fn elapsed(ms: i64) -> String {
    fill(&elapsed_shapes(), ms.max(0))
}

/// Each kind's stretches, for an app to keep: asked once.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct SpanShapes {
    pub ago: Vec<SpanShape>,
    pub deletes_in: Vec<SpanShape>,
    pub stale_for: Vec<SpanShape>,
    pub elapsed: Vec<SpanShape>,
    /// The time since background work's turn ended, after `background_head`.
    pub background: Vec<SpanShape>,
    /// Background work's heads by its count of jobs (`background_heads`).
    pub background_heads: Vec<String>,
    /// A chat's Stop control as it counts (`stop::stop_shapes`).
    pub stop: crate::stop::KitStopShapes,
}

#[cfg_attr(feature = "ffi", uniffi::export(name = "words_span_shapes"))]
pub fn span_shapes() -> SpanShapes {
    SpanShapes {
        ago: ago_shapes(),
        deletes_in: deletes_shapes(),
        stale_for: stale_shapes(),
        elapsed: elapsed_shapes(),
        background: background_shapes(),
        background_heads: background_heads(),
        stop: crate::stop::stop_shapes(),
    }
}

/// `span_ms` in the words of the stretch it falls in; a negative span counts as none.
pub fn fill(shapes: &[SpanShape], span_ms: i64) -> String {
    let Some(shape) = shapes
        .iter()
        .find(|s| span_ms >= s.from_ms && s.until_ms.is_none_or(|until| span_ms < until))
    else {
        return String::new();
    };
    let mut rest = span_ms.max(0);
    let mut text = shape.template.clone();
    for (key, unit) in UNITS {
        if text.contains(key) {
            let whole = rest / unit;
            rest -= whole * unit;
            text = text.replace(key, &whole.to_string());
        }
    }
    text
}

/// How long ago, briefly: "now", "5m", "3h", "2d", "1w"; nothing when the time is unknown.
pub fn ago(ms: i64, now_ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    fill(&ago_shapes(), now_ms - ms)
}

/// How long ago something was recorded: "just now", "5 min ago", "3 hours ago", "1 day ago".
#[cfg_attr(feature = "ffi", uniffi::export(name = "words_recorded_ago"))]
pub fn recorded_ago(at_ms: i64, now_ms: i64) -> String {
    let minutes = (now_ms - at_ms).max(0) / 60_000;
    let said = |count: i64, unit: &str| {
        let plural = if count == 1 { "" } else { "s" };
        format!("{count} {unit}{plural} ago")
    };
    match minutes {
        0 => "just now".to_owned(),
        1..60 => format!("{minutes} min ago"),
        60..1440 => said(minutes / 60, "hour"),
        _ => said(minutes / 1440, "day"),
    }
}

/// When auto-delete removes a stopped conversation, as its row says it: in
/// days, hours under a day, minutes under an hour, each rounded down, and
/// "Deletes soon" once due.
pub fn deletes_in(deletes_ms: i64, now_ms: i64) -> String {
    fill(&deletes_shapes(), deletes_ms - now_ms)
}

/// How long an agent's status has gone unreported, as its chat says it:
/// "Status stale for 3h", from when it last was.
pub fn stale_for(stale_ms: i64, now_ms: i64) -> String {
    if stale_ms <= 0 {
        return "Status stale".to_owned();
    }
    fill(&stale_shapes(), now_ms - stale_ms)
}

/// When a limited agent's usage limit resets, as its chat says it: "Resets
/// in 2h 10m", minutes under an hour, days past one, "Resets soon" once due;
/// nothing when unknown.
#[cfg_attr(feature = "ffi", uniffi::export(name = "words_limit_resets"))]
pub fn limit_resets(resets_ms: Option<i64>, now_ms: i64) -> String {
    let Some(resets_ms) = resets_ms else {
        return String::new();
    };
    let whole = ((resets_ms - now_ms) as f64 / 60_000.0).ceil() as i64;
    if whole < 1 {
        "Resets soon".to_owned()
    } else if whole < 60 {
        format!("Resets in {whole}m")
    } else if whole < 1440 {
        match whole % 60 {
            0 => format!("Resets in {}h", whole / 60),
            minutes => format!("Resets in {}h {minutes}m", whole / 60),
        }
    } else {
        format!("Resets in {}d {}h", whole / 1440, whole % 1440 / 60)
    }
}

/// Background work keeping an agent's ended turn running, as its chat says
/// it in place of a turn's timer: "Background · 2 jobs · 12m", the time since
/// the turn ended ("just now" under a minute); "Background" when unknown.
pub fn background(jobs: u32, since_ms: Option<i64>, now_ms: i64) -> String {
    let mut words = background_head(jobs);
    if let Some(since) = since_ms.filter(|since| *since > 0) {
        words.push_str(" · ");
        words.push_str(&fill(&background_shapes(), now_ms - since));
    }
    words
}

/// Background work's line before its time: "Background · 2 jobs".
pub fn background_head(jobs: u32) -> String {
    let heads = background_heads();
    heads[(jobs as usize).min(heads.len() - 1)].replace("{n}", &jobs.to_string())
}

/// Background work's heads by its count of jobs: none, one, and more, `{n}`
/// standing for the count.
pub fn background_heads() -> Vec<String> {
    ["Background", "Background · 1 job", "Background · {n} jobs"]
        .map(str::to_owned)
        .to_vec()
}

/// The time since background work's turn ended: `ago`'s stretches, "just now" under a minute.
pub fn background_shapes() -> Vec<SpanShape> {
    ago_shapes()
        .into_iter()
        .map(|shape| SpanShape {
            template: if shape.template == "now" {
                "just now".to_owned()
            } else {
                shape.template
            },
            ..shape
        })
        .collect()
}

/// A harness's name as it declares it; an id it does not know as itself, and
/// "Agent" for none.
pub fn provider_name(harnesses: &[Harness], provider: &str) -> String {
    match harnesses.iter().find(|harness| harness.id == provider) {
        Some(harness) => harness.name.clone(),
        None if provider.is_empty() => "Agent".to_owned(),
        None => provider.to_owned(),
    }
}

/// A plan as people write it: "max 20x" is "Max 20x".
#[cfg_attr(feature = "ffi", uniffi::export(name = "words_plan_name"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = wordsPlanName))]
pub fn plan_name(plan: &str) -> String {
    plan.split(' ')
        .filter(|word| !word.is_empty())
        .map(capitalized)
        .collect::<Vec<_>>()
        .join(" ")
}

/// A login by the computer it is on: "Claude on desk", "Codex on the coordinator". `host` is
/// the agent's own computer by name; none reads "this computer". A harness's own is "Its own login".
#[cfg_attr(feature = "ffi", uniffi::export(name = "words_login"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = wordsLogin))]
pub fn login(provider: &str, source: &str, host: Option<String>) -> String {
    use vendetta_app_wire::LoginProvider;
    let provider = match LoginProvider::parse(provider).unwrap_or(LoginProvider::Claude) {
        LoginProvider::Native => return "Its own login".to_owned(),
        provider => provider.label(),
    };
    let on = match source {
        "coordinator" => "the coordinator",
        _ => host.as_deref().unwrap_or("this computer"),
    };
    format!("{provider} on {on}")
}

/// A subagent's status, as the strip and its sheet word it.
#[cfg_attr(feature = "ffi", uniffi::export(name = "words_subagent_status"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = wordsSubagentStatus))]
pub fn subagent_status(status: &str) -> String {
    match status {
        "pending" => "Starting",
        "waiting" => "Waiting",
        _ => "Working",
    }
    .to_owned()
}

/// A harness's permission mode in words, as the composer's settings line shows it; the default
/// mode, and an empty one, read as nothing. `acceptEdits` is "accept edits", `bypassPermissions`
/// "bypass", `dontAsk` "don't ask"; any other name is split at its capitals, `_` and `-` into
/// lowercase words.
pub fn permission_mode_label(mode: &str) -> Option<String> {
    match mode {
        "" | "default" => None,
        "acceptEdits" => Some("accept edits".to_owned()),
        "bypassPermissions" => Some("bypass".to_owned()),
        "dontAsk" => Some("don't ask".to_owned()),
        "plan" | "auto" => Some(mode.to_owned()),
        other => {
            let mut words = String::new();
            let mut last: Option<char> = None;
            for c in other.chars() {
                if matches!(c, '_' | '-') {
                    if !words.ends_with(' ') {
                        words.push(' ');
                    }
                } else {
                    if c.is_uppercase() && last.is_some_and(|l| l.is_lowercase()) {
                        words.push(' ');
                    }
                    words.extend(c.to_lowercase());
                }
                last = Some(c);
            }
            Some(words.trim().to_owned()).filter(|w| !w.is_empty())
        }
    }
}
