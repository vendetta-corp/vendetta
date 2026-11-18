//! OpenCode as a Vendetta provider: launched and resumed by session ID; its
//! transcripts are not read.

use anyhow::Result;
use vendetta_protocol::Provider;
use vendetta_provider::{ProviderPlugin, ResumeTarget};

pub struct OpenCode;

impl ProviderPlugin for OpenCode {
    fn id(&self) -> Provider {
        Provider::OpenCode
    }
    fn resume_arguments<'a>(&self, target: &ResumeTarget<'a>) -> Result<Vec<&'a str>> {
        Ok(vec!["--session", target.session_id])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resumes_by_session_and_identifies_by_name() {
        let target = ResumeTarget {
            session_id: "ses_1",
            session_file: "",
            cwd: "/",
        };
        assert_eq!(
            OpenCode.resume_arguments(&target).unwrap(),
            ["--session", "ses_1"]
        );
        assert!(OpenCode.identifies("opencode", b"opencode\0"));
        assert!(!OpenCode.identifies("node", b"node\0opencode\0"));
    }
}
