use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// An agent harness Vendetta recognizes. Serialized as its lowercase name in
/// every wire and file format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Codex,
    Omp,
    Claude,
    OpenCode,
    Gemini,
    Aider,
}

impl Provider {
    pub const ALL: [Self; 6] = [
        Self::Codex,
        Self::Omp,
        Self::Claude,
        Self::OpenCode,
        Self::Gemini,
        Self::Aider,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Omp => "omp",
            Self::Claude => "claude",
            Self::OpenCode => "opencode",
            Self::Gemini => "gemini",
            Self::Aider => "aider",
        }
    }

    /// Transcripts Vendetta can read, resolve, and resume exactly.
    pub const fn has_transcripts(self) -> bool {
        matches!(self, Self::Omp | Self::Codex | Self::Claude)
    }

    /// The guarded native bridge accepts image input.
    pub const fn has_native_images(self) -> bool {
        matches!(self, Self::Omp | Self::OpenCode)
    }

    /// A native extension or Mod answers questions and delivers images.
    pub const fn has_native_interaction(self) -> bool {
        matches!(self, Self::Omp | Self::OpenCode | Self::Claude)
    }

    /// The Claude Mod runs inside it: it reports usage, subagent tool calls,
    /// approvals, and the fates of the prompts it took, verifies its helper as
    /// the native peer, takes a prompt itself only while idle, and names the
    /// conversation from the prompt it names.
    pub const fn has_mod(self) -> bool {
        matches!(self, Self::Claude)
    }

    /// The native bridge reports the agent's todos and slash commands.
    pub const fn has_native_reports(self) -> bool {
        matches!(self, Self::Omp | Self::Claude)
    }

    /// Takes a conversation's display name as a launch argument.
    pub const fn names_at_launch(self) -> bool {
        matches!(self, Self::Claude)
    }

    /// Resumes an exact conversation from its transcript file (`--resume FILE`).
    pub const fn resumes_from_file(self) -> bool {
        matches!(self, Self::Omp | Self::Claude)
    }

    /// `/new` from a chat resets its idle conversation in the same process.
    pub const fn resets_from_chat(self) -> bool {
        matches!(self, Self::Omp)
    }

    /// `/queue` from a chat queues a prompt behind the running turn.
    pub const fn queues_prompts(self) -> bool {
        matches!(self, Self::Omp)
    }

    /// Its native questions take a free-text note beside the chosen options.
    pub const fn has_question_notes(self) -> bool {
        matches!(self, Self::Omp)
    }

    /// A running agent's model and effort change through its own commands:
    /// Claude's `/model` and `/effort` through its Mod, queued behind a
    /// running turn; OMP's `/switch` and `/effort`, typed while idle.
    pub const fn changes_model_live(self) -> bool {
        matches!(self, Self::Omp | Self::Claude)
    }

    /// Launches with and resumes under a session capability profile.
    pub const fn has_session_profiles(self) -> bool {
        matches!(self, Self::Omp | Self::Claude)
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|provider| provider.as_str() == name)
    }
}

impl fmt::Display for Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Provider {
    type Err = anyhow::Error;

    fn from_str(name: &str) -> anyhow::Result<Self> {
        Self::parse(name).ok_or_else(|| anyhow::anyhow!("Unknown provider: {name}"))
    }
}

impl PartialEq<str> for Provider {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Provider {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for Provider {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<Provider> for str {
    fn eq(&self, other: &Provider) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<Provider> for &str {
    fn eq(&self, other: &Provider) -> bool {
        *self == other.as_str()
    }
}

impl PartialEq<Provider> for String {
    fn eq(&self, other: &Provider) -> bool {
        self == other.as_str()
    }
}

/// The providers Vendetta starts agents of.
pub const LAUNCHABLE: [Provider; 4] = [
    Provider::Codex,
    Provider::Omp,
    Provider::Claude,
    Provider::OpenCode,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_through_text_and_json() {
        for provider in Provider::ALL {
            assert_eq!(provider.as_str().parse::<Provider>().unwrap(), provider);
            let json = serde_json::to_string(&provider).unwrap();
            assert_eq!(json, format!("\"{provider}\""));
            assert_eq!(serde_json::from_str::<Provider>(&json).unwrap(), provider);
        }
        assert!(Provider::parse("Claude").is_none());
        assert!(serde_json::from_str::<Provider>("\"pi\"").is_err());
    }
}
