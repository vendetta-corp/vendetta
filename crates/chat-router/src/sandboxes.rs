//! Agents in project sandboxes (docs/sandboxes.md): the worker's refusals, which
//! say nothing reached the sandbox, and `/photo PATH`, read inside the sandbox.
//! Nothing here opens a path a sandbox agent names on this host.

use super::{Agent, Router};
use crate::app_wire::Refusal;
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::json;
use std::{fmt, path::Path};
use vendetta_media::Image;

/// The worker refused a request about a sandbox before it reached it: never
/// uncertain, and its sentence is for the owner.
#[derive(Debug)]
pub(crate) struct SandboxRefused {
    sentence: String,
    /// The worker's code; none for a refusal the router itself makes.
    reason: Option<Refusal>,
    /// The conversation it names can't continue: its record or transcript is gone.
    pub(super) gone: bool,
    /// The place asked did not answer (`vendetta_protocol_rt::unanswered`).
    pub(super) unanswered: bool,
}

impl SandboxRefused {
    /// A refusal the router itself makes, nothing having been sent.
    pub(crate) fn new(sentence: &str) -> Self {
        Self {
            sentence: sentence.to_owned(),
            reason: None,
            gone: false,
            unanswered: false,
        }
    }

    /// [`Self::new`], for a conversation that can't continue.
    pub(crate) fn gone(sentence: &str) -> Self {
        Self {
            gone: true,
            ..Self::new(sentence)
        }
    }

    /// Whether it is over by itself: what was asked can't be reached, or taken, only now.
    pub(super) fn passes(&self) -> bool {
        use Refusal::{Busy, CoordinatorUnreachable, Starting, Unreachable, Updating};
        matches!(
            self.reason,
            Some(
                Busy | CoordinatorUnreachable
                    | Starting
                    | Unreachable
                    | Updating
                    | Refusal::WorkerUnreachable
            )
        )
    }

    /// The refusal a worker error is, from its text.
    pub(crate) fn from_error(error: &anyhow::Error) -> Option<Self> {
        let text = error.to_string();
        let (reason, sentence) = Refusal::parse(&text)?;
        Some(Self {
            reason: Some(reason),
            sentence: sentence
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .take(300)
                .collect(),
            gone: false,
            unanswered: vendetta_protocol_rt::unanswered(error),
        })
    }

    /// What the log says of `method` refused as not this caller's to make, never
    /// its sentence. A sandbox that can't take a call now is not logged: that
    /// is routine, and the router may ask it again on every tick.
    pub(crate) fn log_line(&self, platform: &str, method: &str) -> Option<String> {
        let reason = self
            .reason
            .filter(|reason| matches!(reason, Refusal::OwnerOnly | Refusal::SharerOnly))?;
        let code = serde_json::to_value(reason).ok()?;
        Some(format!(
            "{platform} messaging: the worker refused {method} ({})",
            code.as_str()?
        ))
    }
}

impl fmt::Display for SandboxRefused {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.sentence)
    }
}

impl std::error::Error for SandboxRefused {}

/// The sandbox refusal anywhere in an error's chain.
pub(super) fn refused(error: &anyhow::Error) -> Option<&SandboxRefused> {
    error.chain().find_map(|source| source.downcast_ref())
}

/// Whether a read by handle says that its agent, or the sandbox, worker or
/// share it was on, is there no more. One that only cannot be asked now is not.
pub(super) fn not_there(error: &anyhow::Error) -> bool {
    match refused(error) {
        Some(refused) => matches!(
            refused.reason,
            Some(
                Refusal::Unavailable
                    | Refusal::WorkerUnreachable
                    | Refusal::ShareNone
                    | Refusal::ShareRevoked
            )
        ),
        None => super::delivery_diagnostics::unknown_agent(error),
    }
}

/// The conversation a final reference names, as this host keys it: a
/// sandbox's reference carries the sandbox's own key and the sandbox's name.
/// Another person's reference carries their own key, wrapped here with their
/// name, and another worker's its own, wrapped with its id.
pub(super) fn final_conversation(reference: &vendetta_protocol::FinalReference) -> Option<String> {
    let own = match &reference.sandbox {
        Some(name) => vendetta_protocol::sandbox_key(name, &reference.conversation)?,
        None => reference.conversation.clone(),
    };
    let shared = match &reference.peer {
        Some(person) => vendetta_protocol::peer_key(person, &own)?,
        None => own,
    };
    match &reference.worker {
        Some(worker) => vendetta_protocol::relayed_key(worker, &shared),
        None => Some(shared),
    }
}

/// A delivered final's reference as a topic under `key` names its
/// conversation: its worker is the key's; none when
/// `key` names another conversation.
pub(super) fn final_for_key(
    reference: &vendetta_protocol::FinalReference,
    key: &str,
) -> Option<vendetta_protocol::FinalReference> {
    let mut moved = reference.clone();
    moved.worker = vendetta_protocol::worker_identity(key).map(|(id, _)| id.to_owned());
    (final_conversation(&moved).as_deref() == Some(key)).then_some(moved)
}

/// Whether a final reference belongs to this agent: the same conversation,
/// session, and provider, and read through the same sandbox, or none.
pub(super) fn final_belongs(reference: &vendetta_protocol::FinalReference, agent: &Agent) -> bool {
    reference.provider == agent.provider
        && reference.session_id == agent.session_id
        && reference.sandbox.as_deref() == agent.sandbox.as_ref().map(|m| m.name.as_str())
        && final_conversation(reference).as_deref() == Some(agent.conversation_key.as_str())
}

impl Router {
    /// `/photo PATH` for an agent whose files this router cannot open: the
    /// image at PATH inside its sandbox or on its worker, read and validated
    /// there and checked again here.
    pub(super) fn agent_photo(&mut self, agent: &Agent, path: &Path) -> Result<Image> {
        let path = path.to_str().context("Invalid photo path")?;
        let reply = self.call(
            "read_agent_file_image",
            json!({"id": agent.id, "path": path}),
        )?;
        ensure!(reply["id"] == agent.id.as_str(), "Invalid photo response");
        let data = reply["image"]["data"].as_str().context("Missing photo")?;
        ensure!(
            data.len() <= vendetta_media::MAX_IMAGE_BYTES.div_ceil(3) * 4,
            "Photo exceeds bounds"
        );
        let image = Image::from_bytes(STANDARD.decode(data)?)?;
        ensure!(
            reply["image"]["mime_type"] == image.mime(),
            "Photo type does not match its bytes"
        );
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_workers_final_reply_belongs_to_its_wrapped_conversation() {
        let reference = vendetta_protocol::FinalReference {
            provider: "claude".into(),
            session_id: "s".into(),
            conversation: "vendetta:conversation:v1/6:claude/1:s".into(),
            path: "/tmp/t.jsonl".into(),
            record_id: "r".into(),
            digest: "0".repeat(64),
            offset: 0,
            device: 0,
            inode: 0,
            sandbox: None,
            peer: None,
            worker: Some("00112233aabbccdd".into()),
        };
        assert_eq!(
            final_conversation(&reference),
            vendetta_protocol::worker_key("00112233aabbccdd", &reference.conversation)
        );
        let on_sandbox = vendetta_protocol::FinalReference {
            sandbox: Some("groceries".into()),
            ..reference.clone()
        };
        let inner = vendetta_protocol::sandbox_key("groceries", &reference.conversation).unwrap();
        assert_eq!(
            final_conversation(&on_sandbox),
            vendetta_protocol::worker_key("00112233aabbccdd", &inner)
        );
    }

    #[test]
    fn refusals_are_told_apart_from_other_errors_by_their_code() {
        let error =
            anyhow::anyhow!("sandbox_unreachable: The sandbox groceries cannot be reached.");
        let refusal = SandboxRefused::from_error(&error).unwrap();
        assert_eq!(
            refusal.to_string(),
            "The sandbox groceries cannot be reached."
        );
        let wrapped = anyhow::Error::new(refusal).context("While sending");
        assert!(refused(&wrapped).is_some());
        assert!(SandboxRefused::from_error(&anyhow::anyhow!("No live agent")).is_none());
    }

    #[test]
    fn a_call_that_is_not_this_callers_is_logged_without_its_sentence() {
        let logged = |error: &'static str| {
            SandboxRefused::from_error(&anyhow::anyhow!(error))
                .unwrap()
                .log_line("telegram", "delete_history")
        };
        for code in ["owner_only", "sharer_only"] {
            let error: &'static str = format!("{code}: the plan for my trip").leak();
            assert_eq!(
                logged(error).unwrap(),
                format!("telegram messaging: the worker refused delete_history ({code})")
            );
        }
        assert_eq!(logged("sandbox_stopped: groceries is stopped"), None);
        assert_eq!(
            SandboxRefused::new("Not here").log_line("telegram", "stop_agent"),
            None
        );
    }
}
