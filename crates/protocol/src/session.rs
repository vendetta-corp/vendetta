use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SessionSettings {
    pub profiles: Vec<Profile>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[serde(rename_all = "lowercase")]
pub enum SessionProvider {
    #[default]
    Omp,
    Claude,
}

impl SessionProvider {
    /// The configured launch default when it supports profiles, otherwise OMP.
    pub fn preferred(default: crate::Provider) -> Self {
        match default {
            crate::Provider::Claude => Self::Claude,
            _ => Self::Omp,
        }
    }

    /// The provider's session profiles, when it has them.
    pub fn of(provider: crate::Provider) -> Option<Self> {
        match provider {
            crate::Provider::Omp => Some(Self::Omp),
            crate::Provider::Claude => Some(Self::Claude),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Omp => "omp",
            Self::Claude => "claude",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    pub description: String,
    pub provider: SessionProvider,
    pub skills: Option<Vec<String>>,
    pub tools: Option<Vec<String>>,
    pub model: Option<String>,
}

fn text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

impl SessionSettings {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.profiles.len() <= 100, "Too many session profiles");
        let mut names = HashSet::new();
        for profile in &self.profiles {
            profile.validate()?;
            ensure!(
                names.insert(&profile.name),
                "Duplicate session profile name"
            );
        }
        Ok(())
    }
}

impl Profile {
    pub fn validate(&self) -> Result<()> {
        ensure!(text(&self.name, 128), "Invalid session profile name");
        if self.provider == SessionProvider::Claude {
            ensure!(
                self.skills.as_ref().is_none_or(Vec::is_empty),
                "Claude skills support inheritance or [] (disable all skills and commands), not an allowlist"
            );
            if let Some(tools) = &self.tools {
                ensure!(
                    tools.iter().all(|tool| matches!(
                        tool.as_str(),
                        "Agent"
                            | "Artifact"
                            | "AskUserQuestion"
                            | "Bash"
                            | "CronCreate"
                            | "CronDelete"
                            | "CronList"
                            | "Edit"
                            | "EndConversation"
                            | "EnterPlanMode"
                            | "EnterWorktree"
                            | "ExitPlanMode"
                            | "ExitWorktree"
                            | "Glob"
                            | "Grep"
                            | "ListAgents"
                            | "ListMcpResourcesTool"
                            | "LSP"
                            | "Monitor"
                            | "NotebookEdit"
                            | "PowerShell"
                            | "PushNotification"
                            | "Read"
                            | "ReadMcpResourceTool"
                            | "RemoteTrigger"
                            | "ReportFindings"
                            | "ScheduleWakeup"
                            | "SendFeedback"
                            | "SendMessage"
                            | "SendUserFile"
                            | "ShareOnboardingGuide"
                            | "Skill"
                            | "SubagentHandback"
                            | "TaskCreate"
                            | "TaskGet"
                            | "TaskList"
                            | "TaskOutput"
                            | "TaskStop"
                            | "TaskUpdate"
                            | "TodoWrite"
                            | "ToolSearch"
                            | "WaitForMcpServers"
                            | "WebFetch"
                            | "WebSearch"
                            | "Workflow"
                            | "Write"
                    )),
                    "Claude tools must be documented native built-in names, not unknown tools, permission rules, patterns or MCP tools"
                );
            }
        }
        ensure!(
            self.description.len() <= 1024 && !self.description.chars().any(char::is_control),
            "Invalid session profile description"
        );
        for values in [&self.skills, &self.tools].into_iter().flatten() {
            ensure!(values.len() <= 128, "Too many profile capabilities");
            let mut seen = HashSet::new();
            for value in values {
                ensure!(
                    text(value, 256)
                        && !value.contains(',')
                        && !value.starts_with('-')
                        && seen.insert(value),
                    "Invalid or duplicate profile capability"
                );
            }
        }
        if let Some(model) = &self.model {
            ensure!(
                text(model, 256) && !model.starts_with('-'),
                "Invalid profile model"
            );
        }
        Ok(())
    }
}
