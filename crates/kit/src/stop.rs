//! A chat's Stop control as both apps show it: Stop; once a Stop has not
//! ended the agent, Stopping with how long it has been; past
//! [`FORCE_STOP_AFTER_MS`], Force stop, which ends that run (`agents
//! force_stop`).
use serde::Serialize;
pub use vendetta_app_wire::FORCE_STOP_AFTER_MS;

/// What a chat's Stop control shows and does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitStopControl {
    /// `stop`, `stopping`, or `force_stop`.
    pub phase: String,
    /// "Stop", "Stopping 0:07", or "Force stop".
    pub label: String,
    /// The `agents` action it sends: `stop` or `force_stop`; none while stopping.
    pub action: Option<String>,
    /// Shown as destructive: Force stop.
    pub destructive: bool,
    /// Until the label next changes, while stopping: draw it again then.
    pub redraw_in_ms: Option<i64>,
}

/// The control for a chat whose `stopping_ms` is as given, at `now_ms`.
pub fn stop_control(stopping_ms: Option<i64>, now_ms: i64) -> KitStopControl {
    let Some(since) = stopping_ms else {
        return KitStopControl {
            phase: "stop".to_owned(),
            label: "Stop".to_owned(),
            action: Some("stop".to_owned()),
            destructive: false,
            redraw_in_ms: None,
        };
    };
    let elapsed = (now_ms - since).max(0);
    if elapsed >= FORCE_STOP_AFTER_MS {
        return KitStopControl {
            phase: "force_stop".to_owned(),
            label: "Force stop".to_owned(),
            action: Some("force_stop".to_owned()),
            destructive: true,
            redraw_in_ms: None,
        };
    }
    let seconds = elapsed / 1000;
    KitStopControl {
        phase: "stopping".to_owned(),
        label: format!("Stopping {}:{:02}", seconds / 60, seconds % 60),
        action: None,
        destructive: false,
        redraw_in_ms: Some(1000 - elapsed % 1000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_then_stopping_with_its_time_then_force_stop() {
        let stop = stop_control(None, 5_000);
        assert_eq!((stop.phase.as_str(), stop.label.as_str()), ("stop", "Stop"));
        assert_eq!(stop.action.as_deref(), Some("stop"));
        let stopping = stop_control(Some(1_000), 8_400);
        assert_eq!(stopping.label, "Stopping 0:07");
        assert_eq!(stopping.action, None);
        assert_eq!(stopping.redraw_in_ms, Some(600));
        // A clock behind the worker's reads no time passed.
        assert_eq!(stop_control(Some(9_000), 8_000).label, "Stopping 0:00");
        let force = stop_control(Some(1_000), 1_000 + FORCE_STOP_AFTER_MS);
        assert_eq!(force.label, "Force stop");
        assert_eq!(force.action.as_deref(), Some("force_stop"));
        assert!(force.destructive && force.redraw_in_ms.is_none());
    }
}
