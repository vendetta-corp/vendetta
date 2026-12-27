//! Reading and answering agent questions, permission approvals, and terminal dialogs.

use super::super::*;
use vendetta_agents::agents::dialogs::asks_natively;
use vendetta_protocol::rpc::conversation::{
    AgentApproval, AgentDialog, AgentQuestion, AnswerAgentApproval, AnswerAgentDialog,
    AnswerAgentQuestion, ApprovalAnswered, DialogAnswered, QuestionAnswered, ReadAgentApproval,
    ReadAgentDialog, ReadAgentQuestion,
};

pub(super) fn read_agent_question(
    control: &mut Control,
    _name: &str,
    arguments: Value,
) -> Result<Value> {
    let args: ReadAgentQuestion = serde_json::from_value(arguments)?;
    let (_, agent) = control.resolve_recent(&args.id)?;
    let start = &control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start;
    let inspection = vendetta_agents::agents::interactive::inspect(&agent, start)?;
    control.still(&args.id)?;
    let images_supported = inspection
        .as_ref()
        .is_some_and(|inspection| inspection.images_supported);
    let (question, call) = inspection.map_or((None, None), |inspection| {
        (inspection.question, inspection.question_call)
    });
    Ok(serde_json::to_value(AgentQuestion {
        id: args.id,
        question_pending: agent.question_pending,
        call: call.filter(|_| question.is_some()),
        question,
        images_supported,
    })?)
}

/// The permission dialogs a natively bridged agent has open, its subagents'
/// too, each of which the owner can answer from the app unless it is `terminal`.
pub(super) fn read_agent_approval(
    control: &mut Control,
    _name: &str,
    arguments: Value,
) -> Result<Value> {
    let args: ReadAgentApproval = serde_json::from_value(arguments)?;
    let (_, agent) = control.resolve(&args.id)?;
    let start = control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start
        .clone();
    let approvals = if agent.state == State::Approval {
        vendetta_agents::agents::interactive::read_approvals(&agent, &start)?
    } else {
        Vec::new()
    };
    Ok(serde_json::to_value(AgentApproval {
        id: args.id,
        approvals,
    })?)
}

/// A dialog an agent waits on in its terminal that no bridge raised (Claude's
/// own confirmations, an MCP server's request, all that Codex shows), for the
/// owner to read: `{id, dialog}`, `dialog` null when none is open, `unread`
/// when that is not known, and `held` why nothing may be typed there though
/// none is. Its `answer` says how the owner can answer it from an app, absent
/// where only the terminal can: an agent in no pane, or a dialog typed into
/// that stayed open.
pub(super) fn read_agent_dialog(
    control: &mut Control,
    _name: &str,
    arguments: Value,
) -> Result<Value> {
    let args: ReadAgentDialog = serde_json::from_value(arguments)?;
    let (pane, agent) = control.resolve(&args.id)?;
    let start = control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start
        .clone();
    // A harness with no Mod tells of none: its screen alone shows one.
    let bridged = vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).has_mod;
    // A permission prompt stays the terminal's, as it was. A harness whose
    // messages go natively (omp) is held only by what typed input meets.
    let typed = args.screen
        || !vendetta_agents::agents::interactive::inspect(&agent, &start)
            .ok()
            .flatten()
            .is_some_and(|inspection| inspection.text_supported);
    let open = if bridged {
        may_ask(&agent, &start)
    } else {
        agent.state != State::Approval && typed
    };
    use vendetta_agents::agents::dialogs::{Open, shown};
    let Open {
        dialog,
        unread,
        held,
    } = if open && !asks_natively(&agent) {
        shown(&agent, &start, pane.as_ref(), &*control.terminals)?
    } else {
        Open::default()
    };
    Ok(serde_json::to_value(AgentDialog {
        id: args.id,
        dialog,
        unread,
        held,
    })?)
}

/// Whether an agent with a Mod may wait on a dialog of its terminal's: one its
/// Mod only names makes it `input` no sooner than the screen was read.
fn may_ask(agent: &vendetta_agents::agents::discovery::Agent, start: &str) -> bool {
    match agent.state {
        State::Input => true,
        State::Approval => false,
        _ => vendetta_agents::agents::interactive::inspect(agent, start)
            .ok()
            .flatten()
            .is_some_and(|inspection| inspection.unseen.is_some()),
    }
}

/// The owner's answer to that dialog, from an app device through the
/// supervised plugin serving it or the chooser: never an agent's, the
/// Master's, or a schedule's. `answered` once its Mod saw it closed;
/// `rejected`, with a `reason`, when nothing was typed; neither when it was
/// typed and the dialog was not seen closing (`not_closed`), the terminal's
/// from then.
pub(super) fn answer_agent_dialog(
    control: &mut Control,
    name: &str,
    arguments: Value,
) -> Result<Value> {
    control.require_owner(name)?;
    let args: AnswerAgentDialog = serde_json::from_value(arguments)?;
    let answered = |answered: bool, rejected: bool, reason: Option<&str>| {
        Ok(serde_json::to_value(DialogAnswered {
            id: args.id.clone(),
            answered,
            rejected,
            reason: reason.map(str::to_owned),
        })?)
    };
    let refused = |reason: &str| answered(false, true, Some(reason));
    let choice = match (args.option, args.text.clone()) {
        (Some(index), None) => vendetta_harness::native::DialogChoice::Option(index),
        (None, Some(text)) => vendetta_harness::native::DialogChoice::Text(text),
        _ => return refused("invalid_answer"),
    };
    let Ok((pane, agent)) = control.controllable(&args.id) else {
        return refused("unavailable");
    };
    let bridged = vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).has_mod;
    let start = control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start
        .clone();
    if (bridged && !may_ask(&agent, &start))
        || (!bridged && agent.state == State::Approval)
        || asks_natively(&agent)
    {
        return refused("closed");
    }
    use vendetta_agents::agents::dialogs::{Outcome, answer};
    match answer(
        &agent,
        &start,
        pane.as_ref(),
        &*control.terminals,
        &args.dialog_id,
        &choice,
    )? {
        Outcome::Answered => answered(true, false, None),
        Outcome::Refused(reason) => refused(reason),
        Outcome::NotClosed => answered(false, false, Some("not_closed")),
        Outcome::Left => answered(false, false, Some("left")),
        Outcome::NotTaken => refused("not_taken"),
    }
}

impl Control {
    /// A plan is the owner's to decide ([`Control::require_owner_decision`]),
    /// wherever its agent runs: asked of a caller's own call before it is
    /// routed, as the agent's worker takes it as the owner's.
    pub(in crate::control::methods) fn plan_for_owner(
        &mut self,
        name: &str,
        arguments: &Value,
    ) -> Result<Option<Value>> {
        let Err(refused) = self.require_owner_decision(name) else {
            return Ok(None);
        };
        // Refused as ever, without a look at the agent.
        self.require_owner(name)?;
        let args: AnswerAgentApproval = serde_json::from_value(arguments.clone())?;
        let closed = |reason: &str| {
            Ok(Some(serde_json::to_value(ApprovalAnswered {
                id: args.id.clone(),
                rejected: true,
                reason: Some(reason.to_owned()),
                ..ApprovalAnswered::default()
            })?))
        };
        let Ok(read) = self.call("read_agent_approval", json!({"id": args.id})) else {
            return closed("unreachable");
        };
        let AgentApproval { approvals, .. } = serde_json::from_value(read)?;
        match approvals.iter().find(|open| open.id == args.approval_id) {
            // Claude's plan is told a moment after its dialog.
            Some(open) if open.plan.is_some() || open.tool == "ExitPlanMode" => Err(refused),
            Some(_) => Ok(None),
            None => closed("closed"),
        }
    }
}

/// The owner's answer to one of those dialogs, from the chooser or an app device
/// through the supervised plugin serving it: never an agent's, the Master's,
/// or a schedule's.
pub(super) fn answer_agent_approval(
    control: &mut Control,
    name: &str,
    arguments: Value,
) -> Result<Value> {
    control.require_owner(name)?;
    let args: AnswerAgentApproval = serde_json::from_value(arguments)?;
    if let Some(words) = &args.words {
        ensure!(!args.allow, "Words go only with a plan's rejection");
        ensure!(
            words.chars().count() <= vendetta_protocol::relayed::MAX_PLAN_WORDS,
            "The words are too long"
        );
    }
    let refused = |reason: &str| {
        Ok(serde_json::to_value(ApprovalAnswered {
            id: args.id.clone(),
            rejected: true,
            reason: Some(reason.to_owned()),
            ..ApprovalAnswered::default()
        })?)
    };
    let Ok((_, agent)) = control.resolve(&args.id) else {
        return refused("exited");
    };
    if agent.state != State::Approval {
        return refused("closed");
    }
    let start = control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start
        .clone();
    match vendetta_agents::agents::interactive::approve(
        &agent,
        &start,
        &args.approval_id,
        args.allow,
        args.words.as_deref(),
    ) {
        Ok(()) => Ok(serde_json::to_value(ApprovalAnswered {
            id: args.id.clone(),
            answered: true,
            allow: Some(args.allow),
            ..ApprovalAnswered::default()
        })?),
        Err(error) if vendetta_agents::agents::interactive::rejected(&error) => refused(
            vendetta_agents::agents::interactive::refusal_of(&error)
                .map_or("unreachable", |why| why.code()),
        ),
        Err(error) => Err(error),
    }
}

pub(super) fn answer_agent_question(
    control: &mut Control,
    _name: &str,
    arguments: Value,
) -> Result<Value> {
    let args: AnswerAgentQuestion = serde_json::from_value(arguments)?;
    let refused = |reason: &str| {
        Ok(serde_json::to_value(QuestionAnswered {
            id: args.id.clone(),
            submitted: false,
            rejected: true,
            reason: Some(reason.to_owned()),
        })?)
    };
    let (_, agent) = match control.writable(&args.id, false) {
        Ok(target) => target,
        Err(_) if control.resolve(&args.id).is_err() => return refused("exited"),
        Err(_) => return refused("closed"),
    };
    let start = &control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start;
    match vendetta_agents::agents::interactive::answer(
        &agent,
        start,
        &args.question_id,
        &args.answers,
        args.cancel,
    ) {
        Ok(()) => Ok(serde_json::to_value(QuestionAnswered {
            id: args.id.clone(),
            submitted: true,
            ..QuestionAnswered::default()
        })?),
        Err(error) if vendetta_agents::agents::interactive::rejected(&error) => refused(
            vendetta_agents::agents::interactive::refusal_of(&error)
                .map_or("unreachable", |why| why.code()),
        ),
        Err(error) => Err(error),
    }
}
