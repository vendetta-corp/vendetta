//! The worker's harnesses as devices get them: in each snapshot and welcome,
//! a `harnesses` event when they change, and their logos as blobs `fetch`
//! returns, named by content (`logo-FORMAT-HASH-ID`) and held in memory.
use super::*;
use std::collections::HashMap;
use vendetta_protocol::rpc::harnesses::HarnessLogo;
use vendetta_protocol::{HarnessInfo, LogoFormat, ProviderId};

/// The harnesses are read again this often even without a core event, in
/// case one was missed while reconnecting.
#[cfg_attr(test, allow(dead_code))]
const RECHECK: Duration = Duration::from_secs(60);

/// Keeps the hub's harnesses the worker's: read on start, again when the core
/// says they changed, and sent to every device when they differ.
#[cfg_attr(test, allow(dead_code))]
pub(super) fn watch_harnesses(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-harnesses".into())
        .spawn(move || {
            let mut events: Option<vendetta_protocol::Client> = None;
            let mut checked: Option<Instant> = None;
            while !shared.stop.load(Ordering::Acquire) {
                if events
                    .as_ref()
                    .is_none_or(vendetta_protocol::Client::closed)
                {
                    events = vendetta_protocol::Client::connect(&shared.control, "messaging")
                        .and_then(|client| {
                            client.subscribe(&[vendetta_protocol::Topic::Harnesses])?;
                            Ok(client)
                        })
                        .ok();
                    if events.is_none() {
                        thread::sleep(Duration::from_secs(5));
                        continue;
                    }
                    // A change while unsubscribed went unannounced.
                    checked = None;
                }
                let Some(client) = events.as_ref() else {
                    continue;
                };
                match client.next_event(Duration::from_secs(1)) {
                    Ok(Some(_)) => {}
                    Ok(None) if checked.is_some_and(|at| at.elapsed() < RECHECK) => continue,
                    Ok(None) => {}
                    Err(_) => {
                        events = None;
                        continue;
                    }
                }
                checked = Some(Instant::now());
                let Ok(listed) = client.request_timeout(
                    &vendetta_protocol::rpc::harnesses::ListHarnesses {},
                    CALL_TIMEOUT,
                ) else {
                    events = None;
                    continue;
                };
                let harnesses = wire_harnesses(&listed.harnesses);
                let held = shared.hub.lock().logos.clone();
                let logos = read_logos(client, &held, &harnesses);
                let mut state = shared.hub.lock();
                state.logos = logos;
                if state.harnesses != harnesses {
                    state.harnesses = harnesses.clone();
                    state.emit(json!({"type": "harnesses", "harnesses": harnesses}));
                    drop(state);
                    shared.hub.changed.notify_all();
                }
            }
        })?;
    Ok(())
}

/// The harnesses as the apps read them: capabilities as strings, logos as
/// blob IDs.
pub(super) fn wire_harnesses(harnesses: &vendetta_protocol::Harnesses) -> Vec<wire::Harness> {
    harnesses.iter().map(wire_harness).collect()
}

fn wire_harness(harness: &HarnessInfo) -> wire::Harness {
    let id = harness.id.as_str();
    let logo = harness.icon.logo.as_ref().map(|logo| wire::HarnessLogo {
        svg: logo_blob(LogoFormat::Svg, &logo.hash, id),
        png: logo_blob(LogoFormat::Png, &logo.hash, id),
        svg_dark: logo
            .dark
            .as_ref()
            .map(|dark| logo_blob(LogoFormat::Svg, dark, id)),
        png_dark: logo
            .dark
            .as_ref()
            .map(|dark| logo_blob(LogoFormat::Png, dark, id)),
    });
    wire::Harness {
        id: id.to_owned(),
        name: harness.name.clone(),
        logo,
        capabilities: harness
            .capabilities
            .iter()
            .filter_map(|capability| {
                serde_json::to_value(capability)
                    .ok()?
                    .as_str()
                    .map(str::to_owned)
            })
            .filter(|capability| capability != "other")
            .collect(),
        efforts: harness.efforts.clone(),
        launchable: harness.launchable,
        running: harness.running,
    }
}

fn format_name(format: LogoFormat) -> &'static str {
    match format {
        LogoFormat::Svg => "svg",
        LogoFormat::Png => "png",
    }
}

fn logo_blob(format: LogoFormat, hash: &str, id: &str) -> String {
    format!("logo-{}-{hash}-{id}", format_name(format))
}

/// A logo blob ID's harness, hash, and format.
fn parse_logo_blob(blob: &str) -> Option<(ProviderId, String, LogoFormat)> {
    let rest = blob.strip_prefix("logo-")?;
    let (format, rest) = rest.split_once('-')?;
    let format = match format {
        "svg" => LogoFormat::Svg,
        "png" => LogoFormat::Png,
        _ => return None,
    };
    let (hash, id) = rest.split_once('-')?;
    let hex = hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit());
    hex.then_some(())?;
    Some((ProviderId::new(id).ok()?, hash.to_owned(), format))
}

pub(super) fn is_logo_blob(blob: &str) -> bool {
    blob.starts_with("logo-")
}

/// A logo blob's bytes and type, as the hub holds it.
pub(super) fn logo(shared: &Shared, blob: &str) -> Result<(Arc<Vec<u8>>, &'static str)> {
    let (_, _, format) = parse_logo_blob(blob).context("The attachment is no longer available")?;
    let mime = match format {
        LogoFormat::Svg => "image/svg+xml",
        LogoFormat::Png => "image/png",
    };
    let bytes = shared.hub.lock().logos.get(blob).cloned();
    Ok((
        bytes.context("The attachment is no longer available")?,
        mime,
    ))
}

/// Every logo blob `harnesses` name.
#[cfg_attr(test, allow(dead_code))]
fn logo_blobs(harnesses: &[wire::Harness]) -> impl Iterator<Item = &String> {
    harnesses
        .iter()
        .filter_map(|harness| harness.logo.as_ref())
        .flat_map(|logo| {
            [
                Some(&logo.svg),
                Some(&logo.png),
                logo.svg_dark.as_ref(),
                logo.png_dark.as_ref(),
            ]
        })
        .flatten()
}

/// The logos `harnesses` name, as held, else read from the worker: an ID
/// names one content. One the worker cannot give is left out, so a device
/// shows the generic icon.
#[cfg_attr(test, allow(dead_code))]
fn read_logos(
    client: &vendetta_protocol::Client,
    held: &HashMap<String, Arc<Vec<u8>>>,
    harnesses: &[wire::Harness],
) -> HashMap<String, Arc<Vec<u8>>> {
    logo_blobs(harnesses)
        .filter_map(|blob| {
            if let Some(bytes) = held.get(blob) {
                return Some((blob.clone(), bytes.clone()));
            }
            let (id, hash, format) = parse_logo_blob(blob)?;
            let data = client
                .request_timeout(&HarnessLogo { id, hash, format }, CALL_TIMEOUT)
                .ok()?
                .data;
            let bytes = STANDARD.decode(data).ok()?;
            Some((blob.clone(), Arc::new(bytes)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::{Capability, IconRef, LogoRef};

    #[test]
    fn harnesses_reach_devices_with_logo_blobs() {
        let hash = "a".repeat(64);
        let dark = "b".repeat(64);
        let harnesses = vendetta_protocol::Harnesses::new(vec![HarnessInfo {
            id: ProviderId::new("some-agent").unwrap(),
            name: "Some Agent".into(),
            icon: IconRef {
                glyph: "S".into(),
                fallback: "Some".into(),
                color: "#000000".into(),
                large_glyph: false,
                logo: Some(LogoRef {
                    hash: hash.clone(),
                    dark: Some(dark.clone()),
                }),
            },
            capabilities: vec![
                Capability::Launch,
                Capability::Other,
                Capability::UsageLimits,
            ],
            efforts: vec!["low".into()],
            launchable: true,
            running: true,
            reset_refusal: None,
        }]);
        let [harness] = &wire_harnesses(&harnesses)[..] else {
            panic!("one harness");
        };
        assert_eq!(harness.capabilities, ["launch", "usage_limits"]);
        let logo = harness.logo.as_ref().unwrap();
        assert_eq!(logo.svg, format!("logo-svg-{hash}-some-agent"));
        assert_eq!(
            logo.png_dark.as_deref(),
            Some(&*format!("logo-png-{dark}-some-agent"))
        );
        let (id, parsed, format) = parse_logo_blob(&logo.png).unwrap();
        assert_eq!(
            (id.as_str(), parsed.as_str(), format),
            ("some-agent", &*hash, LogoFormat::Png)
        );
        for bad in [
            "logo-gif-aaaa-x".to_owned(),
            format!("logo-svg-{}-x", "z".repeat(64)),
            format!("logo-svg-{hash}-Bad_Id"),
            format!("logo-svg-{hash}"),
            "avatar-1".into(),
        ] {
            assert!(parse_logo_blob(&bad).is_none(), "{bad}");
        }
    }
}
