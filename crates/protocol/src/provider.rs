use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// An agent harness Muxscope recognizes. Serialized as its lowercase name in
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

    /// Transcripts Muxscope can read, resolve, and resume exactly.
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
