//! The launch calls a harness answers from its plugin: the arguments a
//! launch, a resume, or a session profile adds, the commands that change a
//! running agent's model, its models and slash commands, and readying a
//! workspace. The worker checks the choice against the declaration first.

use super::Kit;
use crate::session::ResumeTarget as Target;
use crate::wire::{
    Arguments, Choice, CommandList, CommandsRequest, CompleteCommand, CompleteRequest,
    LaunchRequest, MasterCommand, MasterRequest, ResumeTarget, TalkCommand, TalkRequest,
};
use anyhow::{Result, ensure};
use std::path::Path;
use vendetta_protocol::Profile;

pub(super) fn launch(kit: &Kit, launch: &LaunchRequest) -> Result<Arguments> {
    ensure!(
        kit.capabilities.launchable,
        "{kit} is not launched by Vendetta"
    );
    let mut arguments = Vec::new();
    let mut environment = Vec::new();
    if launch.unattended {
        let unattended = kit.unattended();
        arguments.extend(unattended.arguments.iter().map(|value| (*value).to_owned()));
        environment.extend(
            unattended
                .environment
                .iter()
                .map(|value| (*value).to_owned()),
        );
    }
    if let Some(name) = &launch.name {
        ensure!(
            kit.capabilities.names_at_launch,
            "{kit} takes no name at launch"
        );
        arguments.extend(kit.name_arguments(name));
    }
    if let Some(id) = &launch.session {
        ensure!(
            kit.capabilities.session_at_launch && kit.valid_session_id(id),
            "{kit} takes no such conversation id at launch"
        );
        arguments.extend(kit.session_arguments(id));
    }
    if let Some(text) = &launch.instructions {
        ensure!(
            kit.capabilities.launch_instructions,
            "{kit} takes no instructions at launch"
        );
        arguments.extend(kit.instructions_arguments(text));
    }
    let choice = &launch.choice;
    arguments.extend(kit.choice_arguments(choice.model.as_deref(), choice.effort.as_deref())?);
    if let Some(profile) = &launch.profile {
        check_profile(kit, profile)?;
        arguments
            .extend(kit.profile_arguments(profile.skills.as_deref(), profile.tools.as_deref()));
        arguments.extend(
            profile
                .model
                .as_deref()
                .map(|model| kit.model_argument(model)),
        );
    }
    Ok(Arguments {
        arguments,
        environment,
    })
}

fn target(target: &ResumeTarget) -> Target<'_> {
    Target {
        session_id: &target.session_id,
        session_file: &target.session_file,
        cwd: &target.cwd,
    }
}

pub(super) fn verify_resume(kit: &Kit, resumed: &ResumeTarget) -> Result<()> {
    kit.verify_resume(&target(resumed))
}

pub(super) fn resume(kit: &Kit, resumed: &ResumeTarget) -> Result<Vec<String>> {
    let resumed = target(resumed);
    kit.verify_resume(&resumed)?;
    Ok(kit
        .resume_arguments(&resumed)?
        .into_iter()
        .map(str::to_owned)
        .collect())
}

pub(super) fn live_commands(kit: &Kit, choice: &Choice) -> Result<Vec<String>> {
    ensure!(
        kit.capabilities.changes_model_live,
        "{kit} cannot change a running agent's model or effort"
    );
    let mut commands = Vec::new();
    commands.extend(
        choice
            .model
            .as_deref()
            .map(|model| kit.model_command(model)),
    );
    commands.extend(
        choice
            .effort
            .as_deref()
            .map(|effort| kit.effort_command(effort)),
    );
    Ok(commands)
}

pub(super) fn check_profile(kit: &Kit, profile: &Profile) -> Result<()> {
    ensure!(
        kit.capabilities.session_profiles,
        "{kit} takes no session profiles"
    );
    kit.check_profile(profile)
}

pub(super) fn prepare(kit: &Kit, cwd: &Path) -> Result<()> {
    ensure!(cwd.is_absolute(), "A launch's directory must be absolute");
    kit.prepare(cwd)
}

pub(super) fn commands(kit: &Kit, request: &CommandsRequest) -> CommandList {
    let (from_agent, commands) =
        kit.commands(request.reported.clone(), request.terminal, &request.cwd);
    CommandList {
        from_agent,
        commands,
    }
}

pub(super) fn master_command(kit: &Kit, request: &MasterRequest) -> Result<MasterCommand> {
    ensure!(kit.capabilities.master, "unsupported: {kit} runs no Master");
    ensure!(
        request.cwd.is_absolute(),
        "invalid: the Master's folder is an absolute path"
    );
    ensure!(
        request
            .arguments
            .iter()
            .all(|argument| !argument.contains('\0'))
            && request
                .resume
                .as_ref()
                .is_none_or(|path| path.is_absolute()),
        "invalid: Master arguments"
    );
    let command = kit.master_command(request)?;
    command
        .check()
        .map_err(|why| anyhow::anyhow!("{kit} answered an invalid command: {why}"))?;
    Ok(command)
}

pub(super) fn complete_command(kit: &Kit, request: &CompleteRequest) -> Result<CompleteCommand> {
    ensure!(
        kit.capabilities.completes,
        "unsupported: {kit} answers no prompt headless"
    );
    check_choice(request.effort.as_deref(), request.model.as_deref())?;
    let command = kit.complete_command(request)?;
    ensure!(
        valid_command(&command.argv, &command.env),
        "{kit} answered an invalid command"
    );
    Ok(command)
}

pub(super) fn talk_command(kit: &Kit, request: &TalkRequest) -> Result<TalkCommand> {
    ensure!(
        kit.capabilities.talks,
        "unsupported: {kit} holds no conversation"
    );
    ensure!(
        !request.system.contains('\0'),
        "invalid: the instructions hold a NUL"
    );
    check_choice(request.effort.as_deref(), request.model.as_deref())?;
    let command = kit.talk_command(request)?;
    ensure!(
        valid_command(&command.argv, &command.env),
        "{kit} answered an invalid command"
    );
    Ok(command)
}

/// A headless command's effort and model, when given.
fn check_choice(effort: Option<&str>, model: Option<&str>) -> Result<()> {
    if let Some(effort) = effort {
        ensure!(
            matches!(effort, "minimal" | "low" | "medium" | "high"),
            "invalid: an effort is minimal, low, medium, or high"
        );
    }
    if let Some(model) = model {
        ensure!(crate::valid_model(model), "invalid: a model is one word");
    }
    Ok(())
}

/// A program to run, no NUL anywhere, and each environment entry `NAME=value`.
fn valid_command(argv: &[String], env: &[String]) -> bool {
    argv.first().is_some_and(|program| !program.is_empty())
        && argv.iter().chain(env).all(|part| !part.contains('\0'))
        && env.iter().all(|assignment| {
            assignment
                .split_once('=')
                .is_some_and(|(name, _)| !name.is_empty())
        })
}

#[cfg(test)]
mod tests {
    use super::super::Served;
    use crate::{Harness, rpc::Remote, wire::*};
    use crate::{Plugin, Unattended, session::ResumeTarget as Target};
    use anyhow::{Result, bail};
    use serde_json::json;
    use std::{path::Path, sync::Arc};
    use vendetta_protocol::{Declaration, Profile};

    /// A harness with every launch call of its own.
    struct Launched;

    impl Plugin for Launched {
        fn id(&self) -> &'static str {
            "claude"
        }
        fn declaration(&self) -> Declaration {
            serde_json::from_value(json!({
                "id": "launched", "name": "Launched",
                "icon": {"glyph": "L", "fallback": "Launched", "color": "#000000"},
                "capabilities": ["launch", "names_at_launch", "session_profiles", "changes_model_live", "completes", "talks", "master"],
                "detect": {"names": ["launched"]},
                "efforts": ["low", "high"],
            }))
            .unwrap()
        }
        fn unattended(&self) -> Unattended {
            Unattended {
                arguments: &["--yes"],
                environment: &["LAUNCHED_ASK=never"],
            }
        }
        fn effort_argument(&self, effort: &str) -> Option<String> {
            Some(format!("--effort={effort}"))
        }
        fn name_arguments(&self, name: &str) -> Vec<String> {
            vec!["--title".into(), name.into()]
        }
        fn profile_arguments(
            &self,
            skills: Option<&[String]>,
            _: Option<&[String]>,
        ) -> Vec<String> {
            skills
                .map(|skills| vec![format!("--skills={}", skills.join(","))])
                .unwrap_or_default()
        }
        fn check_profile(&self, profile: &Profile) -> Result<()> {
            if profile
                .tools
                .as_ref()
                .is_some_and(|tools| tools.iter().any(|tool| tool == "Bad"))
            {
                bail!("Bad is no tool");
            }
            Ok(())
        }
        fn verify_resume(&self, target: &Target<'_>) -> Result<()> {
            if target.session_file.is_empty() {
                bail!("Its transcript is gone");
            }
            Ok(())
        }
        fn resume_arguments<'a>(&self, target: &Target<'a>) -> Result<Vec<&'a str>> {
            Ok(vec!["--resume", target.session_id])
        }
        fn model_command(&self, model: &str) -> String {
            format!("/switch {model}")
        }
        fn models(&self, request: &crate::wire::ModelsRequest) -> Vec<crate::wire::OfferedModel> {
            vec![crate::wire::OfferedModel {
                id: format!("model-{}", request.environment.len()),
                name: format!("Model {}", request.environment.len()),
                login: None,
                source: None,
                efforts: None,
            }]
        }
        fn start_defaults(
            &self,
            request: &crate::wire::DefaultsRequest,
        ) -> Vec<crate::wire::StartDefault> {
            request.answered(|folder| crate::wire::StartDefault {
                model: folder.map(|folder| folder.display().to_string()),
                ..Default::default()
            })
        }
        fn prepare(&self, cwd: &Path) -> Result<()> {
            std::fs::write(cwd.join("prepared"), "")?;
            Ok(())
        }
        fn master_command(&self, request: &MasterRequest) -> Result<MasterCommand> {
            let program = if request.arguments.is_empty() {
                "launched-master"
            } else {
                "-x"
            };
            Ok(MasterCommand {
                argv: vec![program.into()],
                env: vec!["MASTER=1".into()],
            })
        }
        fn talk_command(&self, request: &TalkRequest) -> Result<TalkCommand> {
            Ok(TalkCommand {
                argv: vec!["launched".into(), "--talk".into(), request.system.clone()],
                env: if request.model.is_some() {
                    vec!["=x".into()]
                } else {
                    Vec::new()
                },
            })
        }
        fn complete_command(&self, request: &CompleteRequest) -> Result<CompleteCommand> {
            Ok(CompleteCommand {
                argv: vec!["launched".into(), "--print".into()],
                env: if request.model.is_some() {
                    vec!["BROKEN".into()]
                } else {
                    Vec::new()
                },
                stdin: Some(request.prompt.clone()),
            })
        }
        fn commands(
            &self,
            reported: Option<Vec<crate::Reported>>,
            terminal: bool,
            _cwd: &str,
        ) -> (bool, Vec<crate::Command>) {
            let names = reported
                .map(|list| list.into_iter().map(|command| command.name).collect())
                .unwrap_or_else(|| vec![if terminal { "typed" } else { "none" }.to_owned()]);
            (
                false,
                names
                    .into_iter()
                    .map(|name| crate::Command {
                        name,
                        description: String::new(),
                        hint: None,
                        source: "builtin".into(),
                    })
                    .collect(),
            )
        }
    }

    /// A harness Vendetta only observes: no launch call is its.
    struct Observed;

    impl Plugin for Observed {
        fn id(&self) -> &'static str {
            "agy"
        }
        fn declaration(&self) -> Declaration {
            serde_json::from_value(json!({
                "id": "observed", "name": "Observed",
                "icon": {"glyph": "O", "fallback": "Observed", "color": "#000000"},
                "capabilities": [], "detect": {"names": ["observed"]},
            }))
            .unwrap()
        }
    }

    /// `check` over `plugin` answered in this process, then over a socket.
    fn dual(plugin: &'static dyn Plugin, check: impl Fn(&dyn Harness)) {
        let served = Arc::new(Served::new(plugin));
        check(served.as_ref());
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("harness.sock");
        let pid = std::process::id();
        crate::rpc::serve_at(&path, served, pid).unwrap();
        let remote = Remote::connect(
            &path,
            plugin.declaration().id,
            pid,
            vendetta_protocol_rt::process::process_start(pid),
        )
        .unwrap();
        check(&remote);
    }

    fn error(result: Result<impl std::fmt::Debug>) -> String {
        format!("{:#}", result.unwrap_err())
    }

    #[test]
    fn a_launch_takes_its_choice_name_profile_and_unattended_start() {
        dual(&Launched, |harness| {
            assert_eq!(
                harness.launch(&LaunchRequest::default()).unwrap(),
                Arguments::default()
            );
            let profile: Profile = serde_json::from_value(json!({
                "provider": "claude", "skills": ["a", "b"], "model": "small",
            }))
            .unwrap();
            let launched = harness
                .launch(&LaunchRequest {
                    session: None,
                    choice: Choice {
                        model: Some("big".into()),
                        effort: Some("high".into()),
                    },
                    profile: Some(profile),
                    unattended: true,
                    name: Some("Gym refund".into()),
                    instructions: None,
                })
                .unwrap();
            // One that takes no workflows at launch refuses them.
            assert!(
                harness
                    .launch(&LaunchRequest {
                        instructions: Some("Review first.".into()),
                        ..LaunchRequest::default()
                    })
                    .is_err()
            );
            assert_eq!(
                launched.arguments,
                [
                    "--yes",
                    "--title",
                    "Gym refund",
                    "--model=big",
                    "--effort=high",
                    "--skills=a,b",
                    "--model=small"
                ]
            );
            assert_eq!(launched.environment, ["LAUNCHED_ASK=never"]);
            let refused: Profile =
                serde_json::from_value(json!({"provider": "claude", "tools": ["Bad"]})).unwrap();
            let launch = LaunchRequest {
                profile: Some(refused.clone()),
                ..LaunchRequest::default()
            };
            assert!(error(harness.launch(&launch)).contains("Bad is no tool"));
            assert!(error(harness.check_profile(&refused)).contains("Bad is no tool"));
        });
    }

    #[test]
    fn a_resume_verifies_its_conversation_first() {
        dual(&Launched, |harness| {
            let target = |file: &str| ResumeTarget {
                session_id: "ses_1".into(),
                session_file: file.into(),
                cwd: "/".into(),
            };
            harness.verify_resume(&target("/saved.jsonl")).unwrap();
            assert_eq!(
                harness.resume(&target("/saved.jsonl")).unwrap(),
                ["--resume", "ses_1"]
            );
            assert!(error(harness.verify_resume(&target(""))).contains("transcript is gone"));
            assert!(error(harness.resume(&target(""))).contains("transcript is gone"));
        });
    }

    #[test]
    fn live_changes_models_commands_and_preparing_are_the_harnesss_own() {
        dual(&Launched, |harness| {
            let choice = Choice {
                model: Some("big".into()),
                effort: Some("low".into()),
            };
            assert_eq!(
                harness.live_commands(&choice).unwrap(),
                ["/switch big", "/effort low"]
            );
            assert_eq!(
                harness
                    .models(&crate::wire::ModelsRequest {
                        environment: vec!["A=1".into(), "B=2".into()],
                        ..Default::default()
                    })
                    .unwrap(),
                [crate::wire::OfferedModel {
                    id: "model-2".into(),
                    name: "Model 2".into(),
                    login: None,
                    source: None,
                    efforts: None,
                }]
            );
            let asked = crate::wire::DefaultsRequest {
                folders: vec!["/shop".into()],
                ..Default::default()
            };
            let defaults = harness.start_defaults(&asked).unwrap();
            assert_eq!(defaults[0], crate::wire::StartDefault::default());
            assert_eq!(defaults[1].model.as_deref(), Some("/shop"));
            let request = |reported: Option<Vec<Reported>>| CommandsRequest {
                reported,
                terminal: true,
                cwd: "/".into(),
            };
            let typed = harness.commands(&request(None)).unwrap();
            assert_eq!(typed.commands[0].name, "typed");
            let reported = Reported {
                name: "own".into(),
                description: String::new(),
                source: "skill".into(),
            };
            assert_eq!(
                harness
                    .commands(&request(Some(vec![reported])))
                    .unwrap()
                    .commands[0]
                    .name,
                "own"
            );
            let directory = tempfile::tempdir().unwrap();
            harness.prepare(directory.path()).unwrap();
            assert!(directory.path().join("prepared").exists());
            assert!(error(harness.prepare(Path::new("relative"))).contains("absolute"));
        });
    }

    #[test]
    fn a_harness_answers_no_launch_call_its_capabilities_do_not_promise() {
        dual(&Observed, |harness| {
            assert!(error(harness.launch(&LaunchRequest::default())).contains("not launched"));
            let named = LaunchRequest {
                name: Some("x".into()),
                ..LaunchRequest::default()
            };
            assert!(error(harness.launch(&named)).contains("not launched"));
            let choice = Choice {
                model: Some("big".into()),
                effort: None,
            };
            assert!(error(harness.live_commands(&choice)).contains("cannot change"));
            let profile: Profile = serde_json::from_value(json!({"provider": "agy"})).unwrap();
            assert!(error(harness.check_profile(&profile)).contains("no session profiles"));
            assert!(harness.models(&Default::default()).unwrap().is_empty());
        });
    }

    #[test]
    fn a_harness_that_completes_gives_its_command_and_one_that_does_not_refuses() {
        dual(&Launched, |harness| {
            let request = |effort: &str, model: Option<&str>| CompleteRequest {
                prompt: "Rewrite this".into(),
                effort: Some(effort.into()),
                model: model.map(str::to_owned),
                program: Vec::new(),
            };
            assert_eq!(
                harness.complete_command(&request("low", None)).unwrap(),
                CompleteCommand {
                    argv: vec!["launched".into(), "--print".into()],
                    env: Vec::new(),
                    stdin: Some("Rewrite this".into()),
                }
            );
            assert!(error(harness.complete_command(&request("max", None))).contains("effort"));
            assert!(error(harness.complete_command(&request("low", Some("-x")))).contains("model"));
            // A command whose environment is not NAME=value is refused.
            assert!(
                error(harness.complete_command(&request("low", Some("small"))))
                    .contains("invalid command")
            );
        });
        dual(&Observed, |harness| {
            let request = CompleteRequest {
                prompt: "x".into(),
                ..CompleteRequest::default()
            };
            assert!(error(harness.complete_command(&request)).contains("no prompt headless"));
        });
    }

    #[test]
    fn a_harness_that_talks_gives_its_command_and_one_that_does_not_refuses() {
        dual(&Launched, |harness| {
            let request = |effort: &str, model: Option<&str>| TalkRequest {
                system: "Speak briefly.".into(),
                effort: Some(effort.into()),
                model: model.map(str::to_owned),
                ..Default::default()
            };
            assert_eq!(
                harness.talk_command(&request("low", None)).unwrap(),
                TalkCommand {
                    argv: vec!["launched".into(), "--talk".into(), "Speak briefly.".into()],
                    env: Vec::new(),
                }
            );
            assert!(error(harness.talk_command(&request("max", None))).contains("effort"));
            assert!(error(harness.talk_command(&request("low", Some("-x")))).contains("model"));
            assert!(
                error(harness.talk_command(&request("low", Some("small"))))
                    .contains("invalid command")
            );
        });
        dual(&Observed, |harness| {
            assert!(
                error(harness.talk_command(&TalkRequest::default())).contains("no conversation")
            );
        });
    }

    #[test]
    fn a_harness_that_runs_the_master_gives_its_launcher_and_one_that_does_not_refuses() {
        dual(&Launched, |harness| {
            let request = |arguments: &[&str], cwd: &str| MasterRequest {
                cwd: cwd.into(),
                arguments: arguments.iter().map(|part| (*part).to_owned()).collect(),
                resume: None,
                program: Vec::new(),
            };
            assert_eq!(
                harness.master_command(&request(&[], "/master")).unwrap(),
                MasterCommand {
                    argv: vec!["launched-master".into()],
                    env: vec!["MASTER=1".into()],
                }
            );
            assert!(error(harness.master_command(&request(&[], "master"))).contains("absolute"));
            // A launcher that reads as a flag is refused.
            assert!(
                error(harness.master_command(&request(&["--model"], "/master")))
                    .contains("invalid command")
            );
        });
        dual(&Observed, |harness| {
            let request = MasterRequest {
                cwd: "/master".into(),
                ..MasterRequest::default()
            };
            assert!(error(harness.master_command(&request)).contains("runs no Master"));
        });
    }
}
