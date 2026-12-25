//! Status cards, the control dashboard, and its private views: payloads, receipts, pins, and read-only navigation.

use super::payload::{ControlKind, has_control, native_payload, prepare_edit};
use super::*;

impl Discord {
    pub(super) fn source_message(&self, destination: &Destination, id: &str) -> Result<Value> {
        let channel = destination
            .thread
            .as_deref()
            .unwrap_or(&destination.channel);
        let Some(view) = self.views.get(id) else {
            return self.pin_message(channel, id);
        };
        ensure!(
            destination == &self.status_root().expect("Discord root")
                && view.expires > Instant::now(),
            RejectedScope("Discord private dashboard view has expired")
        );
        // Only the originating interaction token can read this ephemeral receipt.
        // Never substitute the event's embedded message when Discord cannot read it.
        let message = self.request(
            "GET",
            &format!("/webhooks/{}/{}/messages/{id}", self.bot, view.token),
            None,
            false,
        )?;
        self.check_view(&message, Some(id))?;
        ensure!(
            canonical_status(&message, &self.guild)?
                == canonical_status(&view.receipt, &self.guild)?,
            RejectedScope("Discord private dashboard source changed")
        );
        Ok(message)
    }

    fn check_view(&self, message: &Value, expected: Option<&str>) -> Result<String> {
        let id = message["id"]
            .as_str()
            .filter(|id| snowflake(id))
            .ok_or(RejectedScope("Invalid Discord private view receipt"))?;
        ensure!(
            expected.is_none_or(|expected| expected == id)
                && message["channel_id"] == self.channel
                && message
                    .get("guild_id")
                    .is_none_or(|guild| guild == &self.guild)
                && message["author"]["id"] == self.bot
                && message["author"]["bot"] == true
                && message
                    .get("webhook_id")
                    .is_none_or(|webhook| webhook == &self.bot)
                && message
                    .get("application_id")
                    .is_none_or(|app| app == &self.bot)
                && message["flags"]
                    .as_u64()
                    .is_some_and(|flags| flags & (components::FLAG | 64) == (components::FLAG | 64))
                && status_marker(message) == Some(components::VIEW_MARKER),
            RejectedScope("Discord private view identity is unconfirmed")
        );
        canonical_status(message, &self.guild)?;
        Ok(id.to_owned())
    }

    pub(super) fn defer_status(&self, delay: Duration) {
        match Instant::now().checked_add(delay) {
            Some(until) => self
                .status_after
                .set(self.status_after.get().max(Some(until))),
            None => self.status_suspended.set(true),
        }
    }

    fn status_operation<T>(&self, operation: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        ensure!(
            !self.status_suspended.get(),
            "Discord cosmetic rate-limit deadline is unrepresentable"
        );
        self.status_mode.set(true);
        let result = operation(self);
        self.status_mode.set(false);
        result
    }

    fn status_payload(&self, message: &Rendered) -> Result<Value> {
        ensure!(
            message.payload["_vendetta_status"] == true,
            "Untrusted Discord status payload"
        );
        canonical_status(&message.payload, &self.guild)
    }

    pub(super) fn reject_view(&mut self, id: &str, token: &str) {
        if self.view_feedback.contains_key(id) || self.view_feedback.len() >= MAX_CALLBACKS {
            return;
        }
        // Read-only feedback is allowed only after owner/guild/application/root admission.
        // Consume before the attempt, including malformed/unknown HTTP outcomes.
        self.view_feedback
            .insert(id.to_owned(), Instant::now() + MEMORY_LIFETIME);
        let mut payload = components::message(vec![components::text(
            "This dashboard view has expired or could not be verified. Open a fresh view from the pinned control dashboard."
        )]).payload;
        payload["flags"] = json!(components::FLAG | 4 | 64);
        let _ = self.request(
            "POST",
            &format!("/webhooks/{}/{token}", self.bot),
            Some(&payload),
            false,
        );
    }

    // Err is strictly preflight: no POST has been attempted, as when a stop
    // came first (`Refused`). Once dispatched,
    // only an explicit rate-limit rejection permits another creation attempt.
    pub(super) fn post_status(
        &mut self,
        destination: &Destination,
        message: &Rendered,
    ) -> Result<StatusCreateOutcome> {
        let desired = self.status_payload(message)?;
        self.status_operation(|this| {
            let channel = this.pin(destination, false)?;
            let mut payload = desired.clone();
            payload["flags"] = json!(components::FLAG | 4 | (1 << 12));
            let receipt = match this.request(
                "POST",
                &format!("/channels/{channel}/messages"),
                Some(&payload),
                true,
            ) {
                Ok(receipt) => receipt,
                Err(error) if error.is::<crate::Refused>() => return Err(error),
                Err(error) => {
                    return Ok(match error.downcast_ref::<RateLimited>() {
                        Some(RateLimited(delay)) => {
                            let remaining = this
                                .status_after
                                .get()
                                .map(|until| until.saturating_duration_since(Instant::now()))
                                .unwrap_or_default();
                            StatusCreateOutcome::Deferred((*delay).max(remaining))
                        }
                        None => StatusCreateOutcome::Uncertain,
                    });
                }
            };
            let Ok(id) = this.check_message(&receipt, &channel, None) else {
                return Ok(StatusCreateOutcome::Uncertain);
            };
            if !status_matches(&receipt, &desired, &this.guild) {
                return Ok(StatusCreateOutcome::Uncertain);
            }
            // The router must durably record this ID before any pin operation.
            Ok(StatusCreateOutcome::Created(id))
        })
    }

    pub(super) fn reconcile_card(
        &mut self,
        destination: &Destination,
        message_id: &str,
        message: &Rendered,
    ) -> Result<bool> {
        ensure!(
            snowflake(message_id),
            RejectedScope("Invalid Discord status message ID")
        );
        let desired = self.status_payload(message)?;
        self.status_operation(|this| {
            let channel = this.pin(destination, false)?;
            let path = format!("/channels/{channel}/messages/{message_id}");
            let current = match this.request_inner("GET", &path, None, true, true) {
                Ok(value) => value,
                Err(error) if error.is::<MissingStatus>() => return Ok(false),
                Err(error) => return Err(error),
            };
            this.check_message(&current, &channel, Some(message_id))?;
            ensure!(
                status_footer(&current),
                RejectedScope("Discord message is not an owned status card")
            );
            if !status_matches(&current, &desired, &this.guild) {
                let mut payload = desired.clone();
                prepare_edit(&mut payload, &current);
                let receipt = this.request("PATCH", &path, Some(&payload), true)?;
                this.check_message(&receipt, &channel, Some(message_id))?;
                ensure!(
                    status_matches(&receipt, &desired, &this.guild),
                    "Discord status edit receipt does not match"
                );
            }
            if current["pinned"] != true {
                let receipt = this.request(
                    "PUT",
                    &format!("/channels/{channel}/messages/pins/{message_id}"),
                    None,
                    true,
                )?;
                ensure!(receipt.is_null(), "Discord status pin receipt is invalid");
            }
            Ok(true)
        })
    }

    pub(super) fn is_live_view(&self, callback_id: &str) -> bool {
        self.interactions
            .get(callback_id)
            .is_some_and(|interaction| {
                interaction.expires > Instant::now()
                    && interaction.destination == self.status_root().expect("Discord root")
                    && self
                        .views
                        .get(&interaction.message_id)
                        .is_some_and(|view| view.expires > Instant::now())
            })
    }

    pub(super) fn show_view(&mut self, id: &str, message: &Rendered) -> Result<()> {
        ensure!(snowflake(id), "Invalid Discord callback ID");
        self.expire_memory();
        // A validation failure also consumes this callback; never replay unknown POST outcomes.
        let interaction = self
            .interactions
            .remove(id)
            .ok_or_else(|| anyhow!("Discord callback is expired or already answered"))?;
        ensure!(
            !self.view_feedback.contains_key(id) && self.view_feedback.len() < MAX_CALLBACKS,
            "Discord dashboard interaction is consumed or memory is full"
        );
        // Keep the ID beyond Discord's token lifetime, without retaining its token.
        self.view_feedback
            .insert(id.to_owned(), Instant::now() + Duration::from_secs(15 * 60));
        ensure!(
            interaction.destination == self.status_root().expect("Discord root"),
            RejectedScope("Private dashboard requires the control channel")
        );
        let mut payload = self.status_payload(message)?;
        ensure!(
            status_marker(&payload) == Some(components::VIEW_MARKER),
            "Private dashboard response requires a view panel"
        );
        ensure!(
            self.views.contains_key(&interaction.message_id) || self.views.len() < MAX_CALLBACKS,
            "Discord private view memory is full"
        );
        self.pin(&interaction.destination, false)?;
        let source = self.source_message(&interaction.destination, &interaction.message_id)?;
        let (custom_id, selected) = interaction.view_action.as_ref().ok_or(RejectedScope(
            "Private dashboard requires a read-only dashboard action",
        ))?;
        ensure!(
            has_control(&source, custom_id, selected)
                && canonical_status(&source, &self.guild).is_ok(),
            RejectedScope("Discord dashboard control is no longer current")
        );
        payload["flags"] = json!(components::FLAG | 4 | 64);
        let previous = self.views.remove(&interaction.message_id);
        let (receipt, token, expires) = if let Some(view) = previous {
            // Navigate within the same private panel instead of stacking followup messages.
            // Remove its receipt before PATCH so an uncertain edit cannot authorize later controls.
            prepare_edit(&mut payload, &source);
            let receipt = self.request(
                "PATCH",
                &format!(
                    "/webhooks/{}/{}/messages/{}",
                    self.bot, view.token, interaction.message_id
                ),
                Some(&payload),
                false,
            )?;
            self.check_view(&receipt, Some(&interaction.message_id))?;
            (receipt, view.token, view.expires)
        } else {
            let receipt = self.request(
                "POST",
                &format!("/webhooks/{}/{}", self.bot, interaction.token),
                Some(&payload),
                false,
            )?;
            (receipt, interaction.token, interaction.expires)
        };
        let message_id = self.check_view(&receipt, None)?;
        ensure!(
            status_matches(&receipt, &payload, &self.guild),
            "Discord private view response unconfirmed; not retried"
        );
        self.views.insert(
            message_id,
            PrivateView {
                token,
                expires,
                receipt,
            },
        );
        Ok(())
    }
}

pub(super) fn status_marker(message: &Value) -> Option<&str> {
    let panels = message["components"].as_array().filter(|p| p.len() == 1)?;
    if panels[0]["type"] != 17 {
        return None;
    }
    let last = panels[0]["components"].as_array()?.last()?;
    if last["type"] != 10 {
        return None;
    }
    let marker = last["content"].as_str()?.trim();
    matches!(
        marker,
        components::AGENT_MARKER
            | components::DASHBOARD_MARKER
            | components::VIEW_MARKER
            | components::INACTIVE_MARKER
    )
    .then_some(marker)
}

fn status_footer(message: &Value) -> bool {
    if message["flags"].as_u64().unwrap_or(0) & components::FLAG != 0 {
        return status_marker(message).is_some();
    }
    // Historical input only: exact saved bot IDs may be upgraded, never created in this form.
    message["embeds"].as_array().is_some_and(|embeds| {
        !embeds.is_empty()
            && embeds.len() <= 10
            && embeds.iter().all(|embed| {
                matches!(
                    embed["footer"]["text"].as_str(),
                    Some("Vendetta agent status" | "Vendetta agent dashboard")
                )
            })
    })
}

pub(super) fn canonical_status(message: &Value, guild: &str) -> Result<Value> {
    let marker = status_marker(message).ok_or_else(|| anyhow!("Discord status marker missing"))?;
    let kind = if marker == components::AGENT_MARKER {
        ControlKind::Agent
    } else if marker == components::INACTIVE_MARKER {
        ControlKind::Inactive
    } else {
        ControlKind::Dashboard
    };
    native_payload(message, kind, guild)
}

pub(super) fn status_matches(receipt: &Value, desired: &Value, guild: &str) -> bool {
    receipt["flags"].as_u64().unwrap_or(0) & components::FLAG != 0
        && canonical_status(receipt, guild).is_ok_and(|current| {
            canonical_status(desired, guild).is_ok_and(|desired| current == desired)
        })
}
