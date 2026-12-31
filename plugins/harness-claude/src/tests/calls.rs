//! What the worker asks Claude besides its transcripts: launch and resume
//! arguments, live model commands, session profiles, slash commands, its
//! account's limits, and its composer.

use super::support::*;
use std::path::Path;
use vendetta_harness::Reported;
use vendetta_harness::{
    Plugin,
    native::{RateLimit, Usage},
    wire::{AccountLimits, Choice, CommandsRequest, LaunchRequest, Limit, LiveLimits},
};
use vendetta_protocol::{Profile, ProviderId};

fn choice(model: Option<&str>, effort: Option<&str>) -> Choice {
    Choice {
        model: model.map(str::to_owned),
        effort: effort.map(str::to_owned),
    }
}

fn launch(request: LaunchRequest) -> anyhow::Result<Vec<String>> {
    Ok(harness().launch(&request)?.arguments)
}

/// A profile's arguments as the worker gets them: its tools among those
/// Claude declares, checked by Claude, then from its launch.
fn profile_arguments(profile: &Profile) -> anyhow::Result<Vec<String>> {
    profile.validate()?;
    let declared = crate::Claude.declaration().profile_tools;
    if let Some(tools) = &profile.tools {
        anyhow::ensure!(
            tools.iter().all(|tool| declared.contains(tool)),
            "unknown tool"
        );
    }
    harness().check_profile(profile)?;
    launch(LaunchRequest {
        profile: Some(profile.clone()),
        ..LaunchRequest::default()
    })
}

fn profile() -> Profile {
    Profile {
        name: "limited".into(),
        description: String::new(),
        provider: ProviderId::new("claude").unwrap(),
        skills: None,
        tools: None,
        model: None,
    }
}

both! {
    fn choices_become_flags_and_efforts_are_declared() {
        assert_eq!(
            launch(LaunchRequest {
                choice: choice(Some("opus"), Some("high")),
                ..LaunchRequest::default()
            })
            .unwrap(),
            ["--model=opus", "--effort=high"]
        );
        // The worker refuses an effort Claude does not declare before asking.
        let efforts = crate::Claude.declaration().efforts;
        assert!(efforts.iter().any(|effort| effort == "high"));
        assert!(!efforts.iter().any(|effort| effort == "minimal"));
    }

    fn live_changes_use_its_own_commands() {
        assert_eq!(
            harness()
                .live_commands(&choice(Some("opus[1m]"), Some("max")))
                .unwrap(),
            ["/model opus[1m]", "/effort max"]
        );
        assert_eq!(
            harness().live_commands(&choice(None, Some("low"))).unwrap(),
            ["/effort low"]
        );
        // The worker refuses an effort Claude does not declare, as `off`.
        let efforts = crate::Claude.declaration().efforts;
        assert!(!efforts.iter().any(|effort| effort == "off"));
    }

    fn it_takes_a_name_at_launch() {
        assert_eq!(
            launch(LaunchRequest {
                name: Some("Gym refund".into()),
                ..LaunchRequest::default()
            })
            .unwrap(),
            ["--name", "Gym refund"]
        );
    }

    fn it_takes_its_conversations_id_at_launch() {
        let with = |id: &str| {
            launch(LaunchRequest {
                session: Some(id.into()),
                ..LaunchRequest::default()
            })
        };
        let id = "13653caf-38b4-4d2c-b792-3852b81c6d49";
        assert_eq!(with(id).unwrap(), ["--session-id", id]);
        assert!(with("--resume").is_err());
    }

    fn native_flags_and_unknown_tools_fail_closed() {
        let mut p = Profile {
            provider: ProviderId::new("claude").unwrap(),
            ..profile()
        };
        assert!(profile_arguments(&p).unwrap().is_empty());
        p.skills = Some(vec![]);
        p.tools = Some(vec![]);
        p.model = Some("sonnet".into());
        assert_eq!(
            profile_arguments(&p).unwrap(),
            ["--disable-slash-commands", "--tools=", "--model=sonnet"]
        );
        p.tools = Some(vec!["Read".into(), "Bash".into()]);
        assert_eq!(profile_arguments(&p).unwrap()[1], "--tools=Read,Bash");
        p.skills = Some(vec!["git-*".into()]);
        assert!(profile_arguments(&p).is_err());
        p.skills = None;
        for tool in [
            "read",
            "Bash(*)",
            "mcp__server__tool",
            "*",
            "UnknownTool",
            "default",
        ] {
            p.tools = Some(vec![tool.into()]);
            assert!(profile_arguments(&p).is_err(), "{tool}");
        }
    }

    fn a_running_agents_reported_commands_are_its_list() {
        let list = harness()
            .commands(&CommandsRequest {
                reported: Some(vec![Reported {
                    name: "compact".into(),
                    description: "compact described".into(),
                    source: "builtin".into(),
                }]),
                terminal: false,
                cwd: String::new(),
            })
            .unwrap();
        assert!(list.from_agent);
        let names: Vec<_> = list.commands.iter().map(|command| command.name.as_str()).collect();
        assert_eq!(names, ["compact"]);
    }

    fn a_transcripts_account_is_the_configuration_folder_above_its_project() {
        let dir = tempdir();
        let transcript = dir.path().join("projects/-work-app/session.jsonl");
        assert_eq!(
            harness().account(&transcript).unwrap(),
            Some(dir.path().to_path_buf())
        );
        assert_eq!(harness().account(Path::new("/tmp/session.jsonl")).unwrap(), None);
    }

    fn live_limits_merge_the_accounts_cache_and_its_sessions_readings() {
        let dir = tempdir();
        let later = (chrono::Utc::now() + chrono::Duration::hours(2)).to_rfc3339();
        std::fs::write(
            dir.path().join(".claude.json"),
            serde_json::json!({
                "oauthAccount": {"accountUuid": "a", "organizationType": "claude_max",
                    "organizationRateLimitTier": "default_claude_max_5x"},
                "cachedUsageUtilization": {"accountUuid": "a", "fetchedAtMs": 1,
                    "utilization": {"seven_day": {"utilization": 40.0, "resets_at": later}}},
            })
            .to_string(),
        )
        .unwrap();
        let reading = Usage {
            limits: vec![RateLimit {
                kind: "five_hour".into(),
                used_percent: 12.5,
                resets_at: Some(later.clone()),
                at_ms: Some(2),
            }],
            cost_usd: None,
            context: None,
        };
        let merged = harness()
            .live_limits(&LiveLimits {
                current: AccountLimits::default(),
                config: Some(dir.path().to_path_buf()),
                readings: vec![reading.clone()],
            })
            .unwrap();
        assert!(merged.plan.is_some(), "the account's plan");
        let windows: Vec<_> = merged
            .limits
            .iter()
            .map(|limit| (limit.window_minutes, limit.used_percent))
            .collect();
        assert!(windows.contains(&(Some(10080), 40.0)), "{windows:?}");
        assert!(windows.contains(&(Some(300), 12.5)), "{windows:?}");
        // With no folder, only the readings and what was known.
        let known = Limit {
            name: "spend".into(),
            scope: None,
            used_percent: 5.0,
            window_minutes: None,
            resets_at_ms: None,
            as_of_ms: None,
        };
        let merged = harness()
            .live_limits(&LiveLimits {
                current: AccountLimits {
                    plan: Some("Pro".into()),
                    limits: vec![known.clone()],
                    email: None,
                },
                config: None,
                readings: vec![reading],
            })
            .unwrap();
        assert_eq!(merged.plan.as_deref(), Some("Pro"));
        assert!(merged.limits.contains(&known));
        assert_eq!(merged.limits.len(), 2);
    }

    fn its_composer_is_read_from_the_screen() {
        let rule = "────────────────────────────────────────";
        let screen = |composer: &str| format!("● Done.\n\n{rule}\n{composer}\n{rule}\n");
        assert_eq!(harness().composer(&screen("❯ ")).unwrap(), Some(false));
        assert_eq!(harness().composer(&screen("❯ unsent")).unwrap(), Some(true));
        assert_eq!(harness().composer("no composer here").unwrap(), None);
    }
}

both! {
    fn a_completion_runs_this_plugins_own_complete_with_the_prompt_on_stdin() {
        let command = harness()
            .complete_command(&vendetta_harness::wire::CompleteRequest {
                prompt: "Rewrite this".into(),
                effort: Some("low".into()),
                model: None,
                program: Vec::new(),
            })
            .unwrap();
        assert!(command.argv[0].ends_with("vendetta-harness-claude"));
        assert_eq!(command.argv[1], "complete");
        assert_eq!(command.stdin.as_deref(), Some("Rewrite this"));
        assert!(command.env.is_empty());
        // `complete` is told the worker's configured program.
        let configured = harness()
            .complete_command(&vendetta_harness::wire::CompleteRequest {
                program: vec!["/opt/b/claude1".into()],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            configured.env,
            [r#"VENDETTA_HARNESS_PROGRAM=["/opt/b/claude1"]"#]
        );
    }
}
