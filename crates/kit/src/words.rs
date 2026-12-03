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

/// A count of tokens as 950, 12.3k, or 4.5M.
#[cfg_attr(feature = "ffi", uniffi::export(name = "words_tokens"))]
pub fn tokens(count: i64) -> String {
    let short = |value: f64, unit: &str| {
        let text = if value < 100.0 {
            fixed(value, 1)
        } else {
            fixed(value, 0)
        };
        format!("{}{unit}", text.strip_suffix(".0").unwrap_or(&text))
    };
    if count < 1000 {
        count.to_string()
    } else if count < 1_000_000 {
        short(count as f64 / 1000.0, "k")
    } else {
        short(count as f64 / 1_000_000.0, "M")
    }
}

/// A file's size as the apps show it beside its name: "512 B", "1.5 KB", "3.2 MB".
pub fn file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / KB)
    } else {
        format!("{:.1} MB", bytes as f64 / KB / KB)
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

/// How long ago, briefly: "now", "5m", "3h", "2d"; nothing when the time is unknown.
#[cfg_attr(feature = "ffi", uniffi::export(name = "words_ago"))]
pub fn ago(ms: i64, now_ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let seconds = (now_ms - ms).max(0) / 1000;
    if seconds < 60 {
        "now".to_owned()
    } else if seconds < 3600 {
        format!("{}m", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h", seconds / 3600)
    } else {
        format!("{}d", seconds / 86_400)
    }
}

/// When auto-delete removes a stopped conversation, as its row says it: in
/// days, hours under a day, minutes under an hour, each rounded down, and
/// "Deletes soon" once due.
#[cfg_attr(feature = "ffi", uniffi::export(name = "words_deletes_in"))]
pub fn deletes_in(deletes_ms: i64, now_ms: i64) -> String {
    let whole = ((deletes_ms - now_ms) as f64 / 60_000.0).floor() as i64;
    if whole < 1 {
        "Deletes soon".to_owned()
    } else if whole < 60 {
        format!("Deletes in {whole}m")
    } else if whole < 1440 {
        format!("Deletes in {}h", whole / 60)
    } else {
        format!("Deletes in {}d", whole / 1440)
    }
}

/// How long an agent's status has gone unreported, as its chat says it:
/// "Status stale for 3h", from when it last was.
#[cfg_attr(feature = "ffi", uniffi::export(name = "words_stale_for"))]
pub fn stale_for(stale_ms: i64, now_ms: i64) -> String {
    match ago(stale_ms, now_ms).as_str() {
        "" | "now" => "Status stale".to_owned(),
        span => format!("Status stale for {span}"),
    }
}

/// When a limited agent's usage limit resets, as its chat says it: "Resets
/// in 2h 10m", minutes under an hour, days past one, "Resets soon" once due;
/// nothing when unknown.
#[cfg_attr(feature = "ffi", uniffi::export(name = "words_limit_resets"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = wordsLimitResets))]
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
#[cfg_attr(feature = "ffi", uniffi::export(name = "words_background"))]
pub fn background(jobs: u32, since_ms: Option<i64>, now_ms: i64) -> String {
    let mut words = "Background".to_owned();
    match jobs {
        0 => {}
        1 => words.push_str(" · 1 job"),
        n => words.push_str(&format!(" · {n} jobs")),
    }
    match since_ms.map(|since| ago(since, now_ms)).as_deref() {
        None | Some("") => {}
        Some("now") => words.push_str(" · just now"),
        Some(span) => words.push_str(&format!(" · {span}")),
    }
    words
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
