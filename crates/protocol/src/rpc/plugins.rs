//! Plugin supervision, services, alerts, notifications, and Live Activities: the methods the control server answers for supervised plugins and the owner (`src/control/server.rs`).

use crate::schema::Typed;

/// This group's methods whose arguments and answer no wire type carries yet.
pub const UNTYPED: &[&str] = &[
    "actions",
    "set_actions",
    "hold_alerts",
    "report_health",
    "report_dictation",
    "dictation_state",
    "report_shown",
    "set_harness",
    "set_providers",
    "provider_inherits",
    "provider_targets",
    "set_services",
    "services",
    "service_call",
    "service_take",
    "service_reply",
    "raise_event",
    "schedule_upsert",
    "schedule_remove",
    "plugin_call",
    "plugin_prompt",
    "notifications",
    "deliver_notifications",
    "notification_delivered",
    "test_notification",
    "config_reload",
    "alert",
    "alerts",
    "cancel_alert",
    "live",
    "live_set",
    "live_end",
    "prompts",
    "command_mode",
    "send_image",
];

/// This group's typed methods, as `crate::schema::typed::<T>()`.
pub(crate) fn schemas() -> Vec<Typed> {
    vec![]
}
