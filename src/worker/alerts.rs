//! Agents' alerts: a short text that sounds on the owner's devices, now or up
//! to a day ahead, in the chat of the agent that set it; a timer is one set a
//! while ahead, which the app counts down. The worker keeps alerts in memory
//! only, so none survive a restart. Each one set, fired, or cancelled
//! publishes an `alerts` event, and `alerts` lists it with its state.

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Duration as Span, Local, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use vendetta_protocol::rpc::alerts::Origin;

/// Alerts waiting to fire.
pub(super) const MAX_PENDING: usize = 64;
/// Fired or cancelled alerts `alerts` lists, the newest first.
const MAX_ENDED: usize = 64;
/// What `vendetta timer` says without text of its own.
const TIMER_TEXT: &str = "Time's up";
pub(super) const MAX_TEXT_CHARS: usize = 300;
/// The furthest ahead an alert may be set.
const MAX_AHEAD_MS: i64 = 24 * 60 * 60 * 1000;
/// A time this little in the past, as from a slow caller, fires at once.
const PAST_SLACK_MS: i64 = 60 * 1000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Sound {
    #[default]
    Ping,
    Chime,
    Bell,
    Alarm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum AlertState {
    Pending,
    Fired,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Alert {
    /// Unique and increasing in the order alerts were set, across restarts.
    pub(crate) id: u64,
    pub(super) text: String,
    pub(super) sound: Sound,
    /// The conversation of the agent it belongs to; `null` for the root chat.
    pub(crate) conversation_key: Option<String>,
    /// What created it; an agent's conversation is `conversation_key`.
    pub(crate) origin: Origin,
    pub(super) set_ms: i64,
    pub(crate) at_ms: i64,
    pub(super) state: AlertState,
    /// When it fired or was cancelled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) ended_ms: Option<i64>,
}

#[derive(Default)]
pub(crate) struct Alerts {
    last_id: u64,
    pending: Vec<Alert>,
    /// Fired and cancelled, the most recently ended first.
    ended: VecDeque<Alert>,
}

impl Alerts {
    /// Sets an alert for `at_ms` (now when absent). Text and time must
    /// already be valid; at most [`MAX_PENDING`] wait at once.
    pub(crate) fn add(
        &mut self,
        text: String,
        sound: Sound,
        at_ms: i64,
        origin: Origin,
        now_ms: i64,
    ) -> Result<Alert> {
        ensure!(
            self.pending.len() < MAX_PENDING,
            "{MAX_PENDING} alerts are already waiting; wait for one to fire"
        );
        self.last_id = (now_ms.max(0) as u64)
            .saturating_mul(1000)
            .max(self.last_id + 1);
        let alert = Alert {
            id: self.last_id,
            text,
            sound,
            conversation_key: origin.conversation_key.clone(),
            origin,
            set_ms: now_ms,
            at_ms,
            state: AlertState::Pending,
            ended_ms: None,
        };
        self.pending.push(alert.clone());
        Ok(alert)
    }

    /// Fires every alert due by `now_ms`, earliest first; true when any did.
    pub(crate) fn fire(&mut self, now_ms: i64) -> bool {
        let (mut due, waiting): (Vec<Alert>, Vec<Alert>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|alert| alert.at_ms <= now_ms);
        self.pending = waiting;
        due.sort_by_key(|alert| (alert.at_ms, alert.id));
        let fired = !due.is_empty();
        for alert in due {
            self.end(alert, AlertState::Fired, now_ms);
        }
        fired
    }

    /// Cancels a pending alert; one that already fired or was cancelled stays.
    pub(crate) fn cancel(&mut self, id: u64, now_ms: i64) -> Result<Alert> {
        let Some(index) = self.pending.iter().position(|alert| alert.id == id) else {
            match self.ended.iter().find(|alert| alert.id == id) {
                Some(alert) if alert.state == AlertState::Fired => {
                    bail!("Alert {id} already sounded")
                }
                Some(_) => bail!("Alert {id} was already cancelled"),
                None => bail!("No alert {id} is waiting"),
            }
        };
        let alert = self.pending.remove(index);
        Ok(self.end(alert, AlertState::Cancelled, now_ms))
    }

    fn end(&mut self, mut alert: Alert, state: AlertState, now_ms: i64) -> Alert {
        alert.state = state;
        alert.ended_ms = Some(now_ms);
        self.ended.push_front(alert.clone());
        self.ended.truncate(MAX_ENDED);
        alert
    }

    /// Pending alerts and the recent fired or cancelled ones, each in its
    /// state, the most recently changed first.
    pub(crate) fn list(&self) -> Vec<&Alert> {
        let mut alerts: Vec<&Alert> = self.pending.iter().chain(&self.ended).collect();
        alerts.sort_by_key(|alert| {
            std::cmp::Reverse((alert.ended_ms.unwrap_or(alert.set_ms), alert.id))
        });
        alerts
    }
}

/// An alert's text: 1 to 300 characters without control characters.
pub(crate) fn text(text: &str) -> Result<String> {
    let text = text.trim();
    ensure!(!text.is_empty(), "An alert needs text");
    ensure!(
        text.chars().count() <= MAX_TEXT_CHARS,
        "An alert's text is at most {MAX_TEXT_CHARS} characters"
    );
    ensure!(
        !text.chars().any(char::is_control),
        "An alert's text is one line without control characters"
    );
    Ok(text.to_owned())
}

/// When an alert fires: `at_ms` within a day from now, or now.
pub(crate) fn time(at_ms: Option<i64>, now_ms: i64) -> Result<i64> {
    let Some(at_ms) = at_ms else {
        return Ok(now_ms);
    };
    ensure!(
        at_ms >= now_ms - PAST_SLACK_MS,
        "That time has passed; an alert fires now or up to a day ahead"
    );
    ensure!(
        at_ms <= now_ms + MAX_AHEAD_MS,
        "An alert fires at most a day ahead"
    );
    Ok(at_ms.max(now_ms))
}

/// A duration such as `90s`, `5m`, `1h30m`, or `2h15m10s`.
pub(super) fn duration(text: &str) -> Result<Span> {
    let invalid = || format!("Invalid duration {text:?}; use a form like 90s, 5m, or 1h30m");
    let mut total = 0i64;
    let mut number = String::new();
    let mut units = String::new();
    for ch in text.trim().chars() {
        if ch.is_ascii_digit() {
            number.push(ch);
            continue;
        }
        let seconds = match ch {
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => bail!(invalid()),
        };
        ensure!(
            !number.is_empty() && !units.contains(ch) && number.len() <= 6,
            invalid()
        );
        // Units go from hours down.
        ensure!(
            units.chars().all(|unit| match unit {
                'h' => true,
                'm' => ch == 's',
                _ => false,
            }),
            invalid()
        );
        units.push(ch);
        total += number
            .parse::<i64>()
            .map_err(|_| anyhow::anyhow!(invalid()))?
            * seconds;
        number.clear();
    }
    ensure!(number.is_empty() && !units.is_empty(), invalid());
    Ok(Span::seconds(total))
}

/// A time: `HH:MM` today in local time, or tomorrow once it has passed
/// today, or an RFC 3339 instant.
pub(super) fn clock(text: &str, now: DateTime<Local>) -> Result<DateTime<Local>> {
    let text = text.trim();
    if let Ok(instant) = DateTime::parse_from_rfc3339(text) {
        return Ok(instant.with_timezone(&Local));
    }
    let time = NaiveTime::parse_from_str(text, "%H:%M").with_context(|| {
        format!("Invalid time {text:?}; use HH:MM in local time or an RFC 3339 instant")
    })?;
    let mut date = now.date_naive();
    for _ in 0..2 {
        // A local time a clock change skips has no instant; the earlier of a
        // repeated hour is the one meant.
        if let Some(at) = Local.from_local_datetime(&date.and_time(time)).earliest()
            && at > now
        {
            return Ok(at);
        }
        date = date.succ_opt().context("Invalid date")?;
    }
    bail!("{text} does not occur in local time today or tomorrow")
}

/// When `vendetta alert` fires: `--in` a duration, `--at` a time, or now.
pub(super) fn when(
    after: Option<&str>,
    at: Option<&str>,
    now: DateTime<Local>,
) -> Result<Option<i64>> {
    match (after, at) {
        (Some(_), Some(_)) => bail!("Give --in or --at, not both"),
        (Some(after), None) => Ok(Some((now + duration(after)?).timestamp_millis())),
        (None, Some(at)) => Ok(Some(clock(at, now)?.timestamp_millis())),
        (None, None) => Ok(None),
    }
}

/// The conversation of the nearest agent among `pid` and its ancestors: an
/// agent `list_agents` lists whose process is that pid with the same start
/// time, so a recycled pid never matches.
pub(crate) fn caller(
    pid: u32,
    processes: &HashMap<u32, (u32, String)>,
    agents: &[Value],
    start: impl Fn(u32) -> String,
) -> Option<String> {
    caller_entry(pid, processes, agents, start)?["conversation_key"]
        .as_str()
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
}

/// The listing entry of the nearest agent among `pid` and its ancestors, as
/// [`caller`] finds it.
pub(crate) fn caller_entry<'a>(
    pid: u32,
    processes: &HashMap<u32, (u32, String)>,
    agents: &'a [Value],
    start: impl Fn(u32) -> String,
) -> Option<&'a Value> {
    let mut current = pid;
    for _ in 0..128 {
        let matching = agents.iter().find(|agent| {
            agent["process_key"]
                .as_str()
                .and_then(vendetta_protocol::process_identity)
                .is_some_and(|(_, _, agent_pid, agent_start)| {
                    agent_pid == current && agent_start == start(current)
                })
        });
        if matching.is_some() {
            return matching;
        }
        let (parent, _) = processes.get(&current)?;
        if *parent <= 1 || *parent == current {
            return None;
        }
        current = *parent;
    }
    None
}

/// Arguments of `vendetta alert`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub(crate) text: String,
    #[serde(default, rename = "in")]
    pub(crate) after: Option<String>,
    #[serde(default)]
    pub(crate) at: Option<String>,
    #[serde(default)]
    pub(crate) sound: Sound,
}

/// Arguments of `vendetta timer`: an alert set
/// `duration` ahead.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Timer {
    pub(crate) duration: String,
    #[serde(default)]
    pub(crate) text: Option<String>,
    #[serde(default)]
    pub(crate) sound: Sound,
}

impl From<Timer> for Request {
    fn from(timer: Timer) -> Self {
        Self {
            text: timer.text.unwrap_or_else(|| TIMER_TEXT.into()),
            after: Some(timer.duration),
            at: None,
            sound: timer.sound,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Cancel {
    pub(crate) id: u64,
}

fn worker() -> Result<vendetta_protocol::Client> {
    let socket = vendetta_protocol::socket_path()?;
    vendetta_protocol::Client::connect(&socket, "alert")
        .context("The Vendetta worker is not running; start it with `vendetta notify start`")
}

/// Sets an alert through the worker, which routes it to the caller's chat.
pub(super) fn request(request: &Request) -> Result<Value> {
    let text = text(&request.text)?;
    let at_ms = when(
        request.after.as_deref(),
        request.at.as_deref(),
        Local::now(),
    )?;
    let mut params = json!({"text": text, "sound": request.sound, "at_ms": at_ms});
    if let Some(agent) = agent() {
        params["agent"] = json!(agent);
    }
    worker()?.call("alert", params)
}

/// `VENDETTA_AGENT`: the agent a detached script's alerts, timers, and Live
/// Activities belong to, when no agent runs it; `vendetta agent key` prints it.
pub(crate) fn agent() -> Option<String> {
    std::env::var("VENDETTA_AGENT")
        .ok()
        .map(|key| key.trim().to_owned())
        .filter(|key| !key.is_empty())
}

/// Where a reply's alert or activity shows, as the CLI words it.
pub(crate) fn chat(reply: &Value) -> String {
    match reply["conversation_key"].as_str() {
        Some(_) if agent().is_none() => "this agent's chat".into(),
        Some(key) => {
            let name = reply["origin"]["name"].as_str().unwrap_or(key);
            format!("the chat of {name}")
        }
        None => "the root chat".into(),
    }
}

/// Cancels a pending alert through the worker.
pub(super) fn cancel(cancel: &Cancel) -> Result<Value> {
    worker()?.call("cancel_alert", json!({"id": cancel.id}))
}

/// `vendetta alert` and `vendetta timer`: print the alert's ID and when it
/// fires.
pub(crate) fn command(alert: &Request, noun: &str) -> Result<()> {
    let set = request(alert)?;
    let at = set["at_ms"]
        .as_i64()
        .and_then(|at| Local.timestamp_millis_opt(at).single())
        .context("The worker's reply has no time")?;
    let chat = chat(&set);
    println!(
        "{noun} {} fires at {} in {chat}; cancel it with vendetta alert --cancel {}.",
        set["id"],
        at.format("%Y-%m-%d %H:%M:%S %:z"),
        set["id"]
    );
    Ok(())
}

/// `vendetta alert --cancel ID`.
pub(crate) fn cancel_command(id: u64) -> Result<()> {
    cancel(&Cancel { id })?;
    println!("Alert {id} is cancelled; it will not sound.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::rpc::alerts::OriginKind;

    fn agent(key: &str) -> Origin {
        Origin {
            kind: OriginKind::Agent,
            name: "Agent".into(),
            conversation_key: Some(key.into()),
        }
    }

    fn process() -> Origin {
        Origin {
            kind: OriginKind::Process,
            name: "watch.py".into(),
            conversation_key: None,
        }
    }

    #[test]
    fn durations_read_hours_minutes_and_seconds_in_order() {
        assert_eq!(duration("90s").unwrap(), Span::seconds(90));
        assert_eq!(duration("5m").unwrap(), Span::minutes(5));
        assert_eq!(duration("1h30m").unwrap(), Span::minutes(90));
        assert_eq!(duration("2h15m10s").unwrap(), Span::seconds(8110));
        assert_eq!(duration(" 0s ").unwrap(), Span::zero());
        for bad in [
            "", "5", "m", "5x", "1m1h", "5m5m", "1.5h", "-5m", "5 m", "9999999s",
        ] {
            assert!(duration(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn clock_times_are_today_or_tomorrow_in_local_time_or_rfc3339() {
        let now = Local.with_ymd_and_hms(2026, 10, 31, 14, 0, 0).unwrap();
        let later = clock("14:30", now).unwrap();
        assert_eq!(
            later,
            Local.with_ymd_and_hms(2026, 10, 31, 14, 30, 0).unwrap()
        );
        let earlier = clock("09:05", now).unwrap();
        assert_eq!(
            earlier,
            Local.with_ymd_and_hms(2026, 11, 1, 9, 5, 0).unwrap()
        );
        assert_eq!(
            clock("14:00", now).unwrap(),
            Local.with_ymd_and_hms(2026, 11, 1, 14, 0, 0).unwrap(),
            "the current minute has passed"
        );
        assert_eq!(
            clock("2026-10-31T13:00:00+01:00", now).unwrap().timestamp(),
            1_793_448_000
        );
        for bad in ["25:00", "9", "noon", "2026-10-31"] {
            assert!(clock(bad, now).is_err(), "{bad:?}");
        }
        assert_eq!(when(None, None, now).unwrap(), None);
        assert_eq!(
            when(Some("5m"), None, now).unwrap(),
            Some(now.timestamp_millis() + 300_000)
        );
        assert!(when(Some("5m"), Some("15:00"), now).is_err());
    }

    #[test]
    fn alerts_fire_now_or_within_a_day() {
        let now = 1_800_000_000_000;
        assert_eq!(time(None, now).unwrap(), now);
        assert_eq!(time(Some(now + 1000), now).unwrap(), now + 1000);
        assert_eq!(time(Some(now - 5000), now).unwrap(), now, "a slow caller");
        assert_eq!(
            time(Some(now + MAX_AHEAD_MS), now).unwrap(),
            now + MAX_AHEAD_MS
        );
        assert!(time(Some(now + MAX_AHEAD_MS + 1), now).is_err());
        assert!(time(Some(now - PAST_SLACK_MS - 1), now).is_err());
        assert_eq!(text("  Next set  ").unwrap(), "Next set");
        assert_eq!(text(&"é".repeat(300)).unwrap().chars().count(), 300);
        for bad in ["", "   ", "two\nlines", "tab\there", "bell\u{7}"] {
            assert!(text(bad).is_err(), "{bad:?}");
        }
        assert!(text(&"x".repeat(301)).is_err());
    }

    #[test]
    fn alerts_fire_once_in_time_order_or_are_cancelled_and_are_bounded() {
        let mut alerts = Alerts::default();
        let now = 1_800_000_000_000;
        let later = alerts
            .add("Later".into(), Sound::Bell, now + 2000, agent("c"), now)
            .unwrap();
        let sooner = alerts
            .add("Sooner".into(), Sound::Ping, now + 1000, process(), now)
            .unwrap();
        assert!(sooner.id > later.id, "IDs follow the order alerts are set");
        let states = |alerts: &Alerts| -> Vec<(String, AlertState)> {
            alerts
                .list()
                .iter()
                .map(|alert| (alert.text.clone(), alert.state))
                .collect()
        };
        assert_eq!(
            states(&alerts),
            [
                ("Sooner".into(), AlertState::Pending),
                ("Later".into(), AlertState::Pending)
            ]
        );
        assert!(!alerts.fire(now + 999));
        assert!(alerts.fire(now + 1000));
        assert_eq!(alerts.list()[0].text, "Sooner");
        assert_eq!(alerts.list()[0].ended_ms, Some(now + 1000));
        assert!(!alerts.fire(now + 1500), "nothing fires twice");
        assert!(alerts.cancel(sooner.id, now + 1500).is_err(), "it sounded");
        assert!(alerts.fire(now + 5000));
        assert_eq!(
            states(&alerts),
            [
                ("Later".into(), AlertState::Fired),
                ("Sooner".into(), AlertState::Fired)
            ],
            "the most recently changed first"
        );
        assert_eq!(
            serde_json::to_value(alerts.list()[0]).unwrap(),
            json!({"id": later.id, "text": "Later", "sound": "bell", "conversation_key": "c",
                   "origin": {"kind": "agent", "name": "Agent", "conversation_key": "c"},
                   "set_ms": now, "at_ms": now + 2000, "state": "fired", "ended_ms": now + 5000})
        );
        // A cancelled alert never fires, and cancels once.
        let timer = alerts
            .add(
                "Rest".into(),
                Sound::Ping,
                now + 90_000,
                process(),
                now + 6000,
            )
            .unwrap();
        let cancelled = alerts.cancel(timer.id, now + 7000).unwrap();
        assert_eq!(
            (cancelled.state, cancelled.ended_ms),
            (AlertState::Cancelled, Some(now + 7000))
        );
        assert!(alerts.cancel(timer.id, now + 8000).is_err());
        assert!(alerts.cancel(12345, now + 8000).is_err());
        assert!(!alerts.fire(now + 100_000));
        assert_eq!(states(&alerts)[0], ("Rest".into(), AlertState::Cancelled));
        // A restart's IDs still increase, following the clock.
        let mut restarted = Alerts::default();
        let next = restarted
            .add("After".into(), Sound::Ping, now + 10, process(), now + 10)
            .unwrap();
        assert!(next.id > sooner.id);

        for index in 0..MAX_PENDING {
            alerts
                .add(
                    format!("{index}"),
                    Sound::Ping,
                    now + 60_000,
                    process(),
                    now,
                )
                .unwrap();
        }
        assert!(
            alerts
                .add("over".into(), Sound::Ping, now, process(), now)
                .is_err()
        );
        assert_eq!(alerts.list().len(), MAX_PENDING + 3);
        assert!(alerts.fire(now + 60_000));
        assert_eq!(alerts.list().len(), MAX_ENDED);
        alerts
            .add("room".into(), Sound::Ping, now, process(), now)
            .unwrap();
    }

    #[test]
    fn timers_are_alerts_set_their_duration_ahead() {
        let timer: Request = serde_json::from_value::<Timer>(json!({"duration": "90s"}))
            .unwrap()
            .into();
        assert_eq!(
            (
                timer.text.as_str(),
                timer.after.as_deref(),
                timer.at,
                timer.sound
            ),
            ("Time's up", Some("90s"), None, Sound::Ping)
        );
        let timer: Request = serde_json::from_value::<Timer>(
            json!({"duration": "25m", "text": "Back to work", "sound": "chime"}),
        )
        .unwrap()
        .into();
        assert_eq!(
            (timer.text.as_str(), timer.sound),
            ("Back to work", Sound::Chime)
        );
        assert!(serde_json::from_value::<Timer>(json!({"text": "x"})).is_err());
    }

    #[test]
    fn the_caller_is_the_nearest_agent_among_its_ancestors_by_pid_and_start() {
        let key =
            |pid: u32, start: &str| vendetta_protocol::process_key("boot", "claude", pid, start);
        let agents = vec![
            json!({"pid": 100, "process_key": key(100, "1000"), "conversation_key": "outer"}),
            json!({"pid": 300, "process_key": key(300, "3000"), "conversation_key": "inner"}),
        ];
        // claude(100) -> bash(200) -> claude(300) -> bash(400) -> vendetta(500)
        let processes: HashMap<u32, (u32, String)> = [
            (100, (1, "claude".to_owned())),
            (200, (100, "bash".to_owned())),
            (300, (200, "claude".to_owned())),
            (400, (300, "bash".to_owned())),
            (500, (400, "vendetta".to_owned())),
            (600, (1, "vendetta".to_owned())),
        ]
        .into();
        let start = |pid: u32| format!("{}", pid * 10);
        assert_eq!(
            caller(500, &processes, &agents, start).as_deref(),
            Some("inner")
        );
        assert_eq!(
            caller(200, &processes, &agents, start).as_deref(),
            Some("outer")
        );
        assert_eq!(
            caller(300, &processes, &agents, start).as_deref(),
            Some("inner")
        );
        assert_eq!(
            caller(600, &processes, &agents, start),
            None,
            "no agent ancestor"
        );
        assert_eq!(
            caller(999, &processes, &agents, start),
            None,
            "an unknown process"
        );
        // A recycled pid is a different process.
        let recycled = |pid: u32| {
            if pid == 300 {
                "3001".into()
            } else {
                start(pid)
            }
        };
        assert_eq!(
            caller(500, &processes, &agents, recycled).as_deref(),
            Some("outer")
        );
        let looped: HashMap<u32, (u32, String)> =
            [(7, (8, "a".to_owned())), (8, (7, "b".to_owned()))].into();
        assert_eq!(caller(7, &looped, &agents, start), None);
    }
}
