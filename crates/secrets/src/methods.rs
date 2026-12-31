//! The worker's `secret_*` methods (docs/protocol.md, "Secrets"): who may
//! call each, their arguments, and their answers; [`Secrets`] does the
//! work. The control server finds the caller ([`Who`]) from the kernel's peer.

use crate::asks::{AskValue, Asking};
use crate::reveal::Revealing;
use crate::{Ask, Fill, Handing, SaveAsk, Secrets, Who, requests::Held};
use anyhow::{Result, anyhow, bail};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{sync::atomic::AtomicBool, time::Duration};
use vendetta_protocol::secrets::{
    self as wire, AgentRef, AuditAnswer, AuditArgs, CallerAnswer, ConfigSecretAnswer,
    ConfigSecretArgs, DecideAnswer, DecideArgs, DoneAnswer, GrantsAnswer, PolicyConfirmArgs,
    PolicySetArgs, RequestsAnswer, RevokeArgs, SecretAskArgs, SecretConfirmArgs, SecretFillAnswer,
    SecretFillArgs, SecretRequestAnswer, SecretRequestArgs, SecretRevealArgs, SecretSaveAnswer,
    SecretSaveArgs, SecretSearchAnswer, SecretSearchArgs,
};

/// Whether `method` is one of these.
pub fn serves(method: &str) -> bool {
    method.starts_with("secret_") || crate::plugin_api::serves(method)
}

fn args<T: DeserializeOwned>(params: Value) -> Result<T> {
    let params = if params.is_null() { json!({}) } else { params };
    serde_json::from_value(params).map_err(|error| anyhow!("Invalid arguments: {error}"))
}

fn empty(params: &Value) -> Result<()> {
    if params.is_null() || params.as_object().is_some_and(|object| object.is_empty()) {
        Ok(())
    } else {
        bail!("This method takes no arguments")
    }
}

/// Who may call: the refusal names the method and who may.
fn refuse(method: &str, who: &str) -> anyhow::Error {
    anyhow!("owner_only: {method} is for {who}")
}

/// What a plugin needs besides the owner's terminal.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// `approves_secrets`, its platform's approvals on: cards and decisions.
    Cards,
    /// `approves_secrets`: grants and the audit.
    Approver,
    /// `approves_secrets` and the app plugin: policy.
    Apps,
}

/// The owner's terminal, or a plugin acting for a paired device with `role`.
fn owner_or(secrets: &Secrets, method: &str, who: &Who, role: Role) -> Result<()> {
    match who {
        Who::Owner => Ok(()),
        Who::Plugin {
            name,
            approves: true,
            apps,
        } => {
            if role == Role::Apps && !apps {
                return Err(refuse(method, "the owner and the app plugin"));
            }
            if role == Role::Cards && !secrets.approvals_on(name)? {
                bail!("owner_only: {name}'s secret approvals are off");
            }
            Ok(())
        }
        _ if role == Role::Apps => Err(refuse(method, "the owner and the app plugin")),
        _ => Err(refuse(
            method,
            "the owner and plugins with approves_secrets",
        )),
    }
}

/// `who`, when it may ask for other workers' open requests: as [`serve`] checks
/// for this worker's own, but for a coordinator's plugin, whose platform each
/// worker turns on or off for its own agents' alone.
pub fn decider(secrets: &Secrets, method: &str, who: &Result<Who, String>) -> Result<Who> {
    let who = who
        .as_ref()
        .map_err(|why| anyhow!("owner_only: {method} is for the owner: {why}"))?;
    if !relayed(who) {
        owner_or(secrets, method, who, Role::Cards)?;
    }
    Ok(who.clone())
}

/// Whether `who` is a coordinator's plugin that approves secrets.
fn relayed(who: &Who) -> bool {
    matches!(who, Who::Plugin { name, approves: true, .. } if name.starts_with(crate::COORDINATOR_PLUGIN))
}

/// Whether `who`, a [`decider`], has this worker's own requests too.
pub fn has_own(secrets: &Secrets, who: &Who) -> bool {
    owner_or(secrets, wire::SECRET_REQUESTS, who, Role::Cards).is_ok()
}

/// Whether `who` may set or confirm the policy: the owner's terminal or the
/// app plugin.
pub(crate) fn may_set_policy(secrets: &Secrets, who: &Who) -> Result<()> {
    owner_or(secrets, wire::SECRET_POLICY_SET, who, Role::Apps)
}

/// Serves `method` for `who`, or refuses with `refusal` when the caller is
/// no agent of this worker's and not the owner.
pub fn serve(
    secrets: &Secrets,
    method: &str,
    params: Value,
    who: Result<Who, String>,
    stop: &AtomicBool,
) -> Result<Value> {
    let who = who.map_err(|why| {
        anyhow!("owner_only: {method} is for the owner, agents, and supervised plugins: {why}")
    })?;
    serve_as(secrets, method, params, &who, stop)
}

/// As [`serve`] for a known caller: what a sandbox's host serves its agents
/// with (`Who::Agent` by the sandbox-wrapped key).
pub fn serve_as(
    secrets: &Secrets,
    method: &str,
    params: Value,
    who: &Who,
    stop: &AtomicBool,
) -> Result<Value> {
    match method {
        wire::SECRET_REVEAL => {
            let mut revealing = revealing(secrets, params, who, stop)?;
            let answer = revealing.answer(stop)?;
            revealing.used("ok");
            Ok(answer)
        }
        wire::SECRET_ASK => {
            let mut asking = asking(secrets, params, who, stop)?;
            let answer = asking.answer()?;
            asking.used("ok");
            Ok(answer)
        }
        _ => serve_plain(secrets, method, params, who, stop),
    }
}

/// [`serve_as`], its answer for a caller that may miss it.
pub fn serve_handing<'a>(
    secrets: &'a Secrets,
    method: &str,
    params: Value,
    who: &Who,
    stop: &AtomicBool,
) -> Handing<'a> {
    match method {
        wire::SECRET_REVEAL => revealing(secrets, params, who, stop).map(Handing::reveal),
        wire::SECRET_ASK => asking(secrets, params, who, stop).map(Handing::ask),
        _ => {
            serve_plain(secrets, method, params, who, stop).map(|answer| Handing::plain(Ok(answer)))
        }
    }
    .unwrap_or_else(|error| Handing::plain(Err(error)))
}

fn revealing<'a>(
    secrets: &'a Secrets,
    params: Value,
    who: &Who,
    stop: &AtomicBool,
) -> Result<Revealing<'a>> {
    if matches!(who, Who::Plugin { .. }) {
        return Err(refuse(wire::SECRET_REVEAL, "agents and the owner"));
    }
    let args: SecretRevealArgs = args(params)?;
    if args.any_vault && !matches!(who, Who::Owner) {
        return Err(refuse("any_vault", "the owner's terminal"));
    }
    let ask = Ask {
        references: args.references,
        reason: args.reason,
        command: args.command,
        wait_ms: args.wait_ms,
        request: args.request,
        any_vault: args.any_vault,
    };
    secrets.revealing(who, &ask, None, stop)
}

fn asking<'a>(
    secrets: &'a Secrets,
    params: Value,
    who: &Who,
    stop: &AtomicBool,
) -> Result<Asking<'a>> {
    let Who::Agent(agent) = who else {
        return Err(refuse(wire::SECRET_ASK, "agents"));
    };
    let args: SecretAskArgs = args(params)?;
    let ask = AskValue {
        label: args.label,
        reason: args.reason,
        command: args.command,
        wait_ms: args.wait_ms,
        request: args.request,
        origin: None,
    };
    secrets.asking(agent, &ask, stop)
}

fn serve_plain(
    secrets: &Secrets,
    method: &str,
    params: Value,
    who: &Who,
    stop: &AtomicBool,
) -> Result<Value> {
    let value = match method {
        wire::SECRET_STATUS => {
            empty(&params)?;
            serde_json::to_value(secrets.status(who, stop)?)?
        }
        wire::SECRET_SEARCH => {
            if matches!(who, Who::Plugin { .. }) {
                return Err(refuse(method, "agents and the owner"));
            }
            let args: SecretSearchArgs = args(params)?;
            let items =
                secrets.search(who, &args.query, args.scheme.as_deref(), args.limit, stop)?;
            serde_json::to_value(SecretSearchAnswer { items })?
        }
        wire::SECRET_REQUEST => {
            let Who::Agent(agent) = who else {
                return Err(refuse(method, "agents"));
            };
            let args: SecretRequestArgs = args(params)?;
            let asked = secrets.ask(
                agent,
                &Ask {
                    references: args.references,
                    reason: args.reason,
                    command: args.command,
                    wait_ms: args.wait_ms,
                    request: args.request,
                    any_vault: false,
                },
                stop,
            )?;
            serde_json::to_value(SecretRequestAnswer {
                state: asked.state,
                request: asked.request,
                granted: asked.granted,
            })?
        }
        wire::SECRET_CONFIRM => {
            let Who::Agent(agent) = who else {
                return Err(refuse(method, "agents"));
            };
            let args: SecretConfirmArgs = args(params)?;
            serde_json::to_value(secrets.confirm_request(
                agent,
                args.subject,
                args.wait_ms,
                args.request.as_deref(),
                stop,
            )?)?
        }
        wire::SECRET_REQUESTS => {
            owner_or(secrets, method, who, Role::Cards)?;
            let args: wire::RequestsArgs = args(params)?;
            let mut requests = secrets.requests(who);
            if let Some(id) = args.request {
                requests.retain(|request| request.id == id);
            }
            serde_json::to_value(RequestsAnswer {
                requests,
                ..RequestsAnswer::default()
            })?
        }
        wire::SECRET_DECIDE => {
            owner_or(secrets, method, who, Role::Cards)?;
            let args: DecideArgs = args(params)?;
            serde_json::to_value(DecideAnswer {
                grant: secrets.decide(who, &args)?,
                missed: Vec::new(),
            })?
        }
        wire::SECRET_GRANTS => {
            if !matches!(who, Who::Agent(_)) {
                owner_or(secrets, method, who, Role::Cards)?;
            }
            empty(&params)?;
            serde_json::to_value(GrantsAnswer {
                grants: secrets.grants(who)?,
            })?
        }
        wire::SECRET_REVOKE => {
            if !matches!(who, Who::Agent(_)) {
                owner_or(secrets, method, who, Role::Cards)?;
            }
            let args: RevokeArgs = args(params)?;
            secrets.revoke(who, &args.grant)?;
            serde_json::to_value(DoneAnswer {})?
        }
        wire::SECRET_AUDIT => {
            owner_or(secrets, method, who, Role::Approver)?;
            let args: AuditArgs = args(params)?;
            let (entries, more) = secrets.audit_page(args.before, args.limit)?;
            serde_json::to_value(AuditAnswer { entries, more })?
        }
        wire::SECRET_POLICY => {
            owner_or(secrets, method, who, Role::Approver)?;
            empty(&params)?;
            serde_json::to_value(secrets.policy_view()?)?
        }
        wire::SECRET_POLICY_SET => {
            owner_or(secrets, method, who, Role::Apps)?;
            let args: PolicySetArgs = args(params)?;
            secrets.set_app_policy(who, args.policy)?;
            serde_json::to_value(DoneAnswer {})?
        }
        wire::SECRET_POLICY_CONFIRM => {
            owner_or(secrets, method, who, Role::Apps)?;
            let args: PolicyConfirmArgs = args(params)?;
            secrets.confirm(who, &args.hash)?;
            serde_json::to_value(DoneAnswer {})?
        }
        wire::SECRET_CONFIG => {
            let Who::Plugin { name, .. } = who else {
                return Err(refuse(method, "supervised plugins"));
            };
            let args: ConfigSecretArgs = args(params)?;
            let wait = args
                .wait_ms
                .map_or(crate::CONFIG_WAIT, Duration::from_millis)
                .min(crate::MAX_CONFIG_WAIT);
            let value = secrets.config_value(name, &args.reference, wait, stop)?;
            serde_json::to_value(ConfigSecretAnswer { value })?
        }
        method if crate::plugin_api::serves(method) => {
            let Who::Plugin { name, .. } = who else {
                return Err(refuse(method, "supervised plugins"));
            };
            let hosted = secrets.hosted();
            return crate::plugin_api::serve(&hosted, &hosted, name, method, params, stop);
        }
        wire::SECRET_CONFIRMED => {
            let Who::Plugin { name, .. } = who else {
                return Err(refuse(method, "the coordinator's plugins"));
            };
            if !name.starts_with(crate::COORDINATOR_PLUGIN) {
                return Err(refuse(method, "the coordinator's plugins"));
            }
            let args: wire::SecretConfirmedArgs = args(params)?;
            serde_json::to_value(wire::SecretConfirmedAnswer {
                confirmed: secrets.reference_confirmed(name, &args.reference)?,
            })?
        }
        wire::SECRET_APPROVALS_CONFIRMED => {
            if !matches!(who, Who::Plugin { name, .. } if name.starts_with(crate::COORDINATOR_PLUGIN))
            {
                return Err(refuse(method, "the coordinator's plugins"));
            }
            let args: wire::ApprovalsConfirmedArgs = args(params)?;
            serde_json::to_value(wire::ApprovalsConfirmedAnswer {
                confirmed: secrets.coordinator_approvals_confirmed(args.off)?,
            })?
        }
        wire::SECRET_SAVE => {
            if matches!(who, Who::Plugin { .. }) {
                return Err(refuse(method, "agents and the owner"));
            }
            let args: SecretSaveArgs = args(params)?;
            let (reference, saved, granted) = secrets.save(
                who,
                SaveAsk {
                    scheme: args.scheme,
                    vault: args.vault,
                    title: args.title,
                    held: Held {
                        fields: args.fields,
                        username: args.username,
                        urls: args.urls,
                        note: args.note,
                    },
                    reason: args.reason,
                    wait_ms: args.wait_ms,
                    request: args.request,
                    hold: args.hold,
                    named: Vec::new(),
                },
                stop,
            )?;
            serde_json::to_value(SecretSaveAnswer {
                reference,
                item: saved.item,
                granted,
                note_missing: saved.note_missing,
            })?
        }
        wire::SECRET_SAVE_CHECK => {
            if matches!(who, Who::Plugin { .. }) {
                return Err(refuse(method, "agents and the owner"));
            }
            serde_json::to_value(secrets.save_check(who, args(params)?, stop)?)?
        }
        wire::SECRET_CALLER | wire::SECRET_FILL => {
            return Err(refuse(
                method,
                "agents of this worker and its fillers, on its own socket",
            ));
        }
        _ => bail!("Unknown tool: {method}"),
    };
    Ok(value)
}

/// `secret_caller {}` for the agent whose process key the control server
/// found among the caller and its ancestors.
pub fn serve_caller(secrets: &Secrets, params: &Value, process_key: &str) -> Result<Value> {
    empty(params)?;
    Ok(serde_json::to_value(CallerAnswer {
        token: secrets.caller_token(process_key)?,
    })?)
}

/// `secret_fill {caller, reference, origin, ...}` from a filler the control
/// server let through, for the live agent its `caller` token named.
pub fn serve_fill(
    secrets: &Secrets,
    agent: &AgentRef,
    args: SecretFillArgs,
    stop: &AtomicBool,
) -> Result<Value> {
    let (value, granted) = secrets.fill(
        agent,
        &Fill {
            reference: args.reference,
            ask: args.ask,
            origin: args.origin,
            reason: args.reason,
            wait_ms: args.wait_ms,
            request: args.request,
        },
        stop,
    )?;
    Ok(serde_json::to_value(SecretFillAnswer { value, granted })?)
}

/// `secret_fill`'s arguments.
pub fn fill_args(params: Value) -> Result<SecretFillArgs> {
    args(params)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(secrets: &Secrets, method: &str, params: Value, who: &Who) -> bool {
        serve_as(secrets, method, params, who, &AtomicBool::new(false))
            .is_err_and(|error| error.to_string().starts_with("owner_only"))
    }

    /// Who asks while the stored policy can't be read is not told that its cards are off,
    /// which would end them; it still reads and decides nothing.
    #[test]
    fn an_unreadable_policy_refuses_a_platform_without_ending_its_cards() {
        let setup = crate::tests::unconfirmed();
        let secrets = &setup.secrets;
        let folder = setup.dir.path().join("secrets");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("policy.json"), "{").unwrap();
        let who = Who::Plugin {
            name: "app".into(),
            approves: true,
            apps: true,
        };
        for method in [wire::SECRET_REQUESTS, wire::SECRET_DECIDE] {
            let error = decider(secrets, method, &Ok(who.clone())).unwrap_err();
            assert!(!format!("{error:#}").contains("owner_only"), "{error:#}");
        }
    }

    /// A platform turned off here has none of this worker's cards, a coordinator's
    /// too, whose other workers each say for themselves.
    #[test]
    fn a_platform_off_here_is_off_for_this_workers_cards_whoever_relays_it() {
        let setup = crate::tests::setup();
        let secrets = &setup.secrets;
        let plugin = |name: &str| Who::Plugin {
            name: name.into(),
            approves: true,
            apps: true,
        };
        let (own, relayed) = (plugin("app"), plugin("coordinator-app"));
        let asks = |who: &Who| decider(secrets, wire::SECRET_REQUESTS, &Ok(who.clone())).is_ok();
        for who in [&own, &relayed] {
            assert!(asks(who) && has_own(secrets, who), "{who:?}");
        }
        let off = json!({"policy": {"approvals": {"app": false}}});
        serve_as(
            secrets,
            wire::SECRET_POLICY_SET,
            off,
            &Who::Owner,
            &AtomicBool::new(false),
        )
        .unwrap();
        for who in [&own, &relayed] {
            assert!(!has_own(secrets, who), "{who:?}");
            assert!(refused(secrets, wire::SECRET_REQUESTS, json!({}), who));
        }
        assert!(asks(&relayed));
        assert!(!asks(&own));
        let agent = Who::Plugin {
            name: "coordinator-other".into(),
            approves: false,
            apps: false,
        };
        assert!(!asks(&agent));
    }

    #[test]
    fn plugins_never_pass_as_the_owner() {
        let setup = crate::tests::setup();
        let secrets = &setup.secrets;
        // Any supervised plugin, such as one an agent added to the config.
        let fake = Who::Plugin {
            name: "fake".into(),
            approves: false,
            apps: false,
        };
        let reveal = json!({"references": ["test://Vault/Item"]});
        for (method, params) in [
            (wire::SECRET_REVEAL, reveal.clone()),
            (wire::SECRET_SEARCH, json!({"query": "x"})),
            (wire::SECRET_REQUEST, reveal.clone()),
            (wire::SECRET_SAVE_CHECK, json!({})),
            (wire::SECRET_REQUESTS, json!({})),
            (wire::SECRET_DECIDE, json!({"request": "r", "allow": true})),
            (wire::SECRET_GRANTS, json!({})),
            (wire::SECRET_REVOKE, json!({"grant": "g"})),
            (wire::SECRET_AUDIT, json!({})),
            (wire::SECRET_POLICY, json!({})),
            (wire::SECRET_POLICY_SET, json!({"policy": {"yolo": true}})),
            (wire::SECRET_POLICY_CONFIRM, json!({"hash": "h"})),
        ] {
            assert!(refused(secrets, method, params, &fake), "{method}");
        }
        // Telegram and Discord decide cards; only the app plugin sets or
        // confirms the policy.
        let telegram = Who::Plugin {
            name: "telegram".into(),
            approves: true,
            apps: false,
        };
        assert!(refused(
            secrets,
            wire::SECRET_POLICY_SET,
            json!({"policy": {"yolo": true}}),
            &telegram
        ));
        assert!(refused(
            secrets,
            wire::SECRET_POLICY_CONFIRM,
            json!({"hash": "h"}),
            &telegram
        ));
        assert!(refused(
            secrets,
            wire::SECRET_REVEAL,
            reveal.clone(),
            &telegram
        ));
        // An agent decides nothing and never reads outside its vaults by flag.
        let agent = Who::Agent(vendetta_protocol::secrets::AgentRef {
            conversation_key: "c".into(),
            title: None,
            provider: None,
            project: None,
            sandbox: None,
            person: None,
            worker: None,
        });
        for (method, params) in [
            (wire::SECRET_REQUESTS, json!({})),
            (wire::SECRET_DECIDE, json!({"request": "r", "allow": true})),
            (wire::SECRET_AUDIT, json!({})),
            (wire::SECRET_POLICY_SET, json!({"policy": {"yolo": true}})),
            (wire::SECRET_POLICY_CONFIRM, json!({"hash": "h"})),
            (
                wire::SECRET_CONFIG,
                json!({"reference": "test://Vault/Item"}),
            ),
            (
                wire::SECRET_REVEAL,
                json!({"references": ["test://Vault/Item"], "any_vault": true}),
            ),
        ] {
            assert!(refused(secrets, method, params, &agent), "{method}");
        }
        // A caller that is neither is refused outright.
        let error = serve(
            secrets,
            wire::SECRET_STATUS,
            json!({}),
            Err("an agent of this worker's runs it".into()),
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(error.to_string().starts_with("owner_only"));
    }
}
