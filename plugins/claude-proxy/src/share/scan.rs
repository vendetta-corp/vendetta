//! Never a skill that embeds secrets: a file named like a credential, or
//! content shaped like a token, refuses the whole skill. Reasons name the
//! file, never what matched.
use regex::bytes::Regex;
use std::{path::Path, sync::OnceLock};

/// Why a file's name alone refuses its skill.
pub fn named(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let credential = name.starts_with(".env")
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name.ends_with(".p12")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.starts_with("id_ecdsa")
        || name.contains("credentials")
        || name.ends_with(".sqlite")
        || name.ends_with(".db");
    credential.then_some("is named like a credential or a database")
}

fn patterns() -> &'static Regex {
    static PATTERNS: OnceLock<Regex> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        Regex::new(concat!(
            r"sk-ant-[A-Za-z0-9_\-]{20,}",
            r"|sk-[A-Za-z0-9]{32,}",
            r"|gh[pousr]_[A-Za-z0-9]{30,}",
            r"|github_pat_[A-Za-z0-9_]{30,}",
            r"|glpat-[A-Za-z0-9_\-]{16,}",
            r"|xox[abposr]-[A-Za-z0-9\-]{10,}",
            r"|AKIA[0-9A-Z]{16}",
            r"|-----BEGIN [A-Z ]*PRIVATE KEY-----",
            r#"|(?i)(api[_-]?key|token|secret|password|bearer)["']?\s*[:=]\s*["'][A-Za-z0-9_\-+/=.]{24,}["']"#,
        ))
        .expect("the scan's patterns compile")
    })
}

/// Whether content holds something shaped like a token or a private key.
pub fn secret_shaped(content: &[u8]) -> bool {
    patterns().is_match(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_shapes_are_found_and_prose_is_not() {
        for secret in [
            format!("key = sk-ant-api03-{}", "x".repeat(30)),
            format!("ghp_{}", "A".repeat(36)),
            "glpat-abcdefghijklmnop1234".to_owned(),
            "AKIAABCDEFGHIJKLMNOP".to_owned(),
            "-----BEGIN OPENSSH PRIVATE KEY-----".to_owned(),
            format!("\"api_key\": \"{}\"", "z".repeat(30)),
        ] {
            assert!(secret_shaped(secret.as_bytes()), "{secret}");
        }
        for prose in [
            "Set your token in the environment: export TOKEN=...",
            "password: \"changeme\"",
            "Use `gh auth token` to print a token.",
        ] {
            assert!(!secret_shaped(prose.as_bytes()), "{prose}");
        }
        assert!(named(Path::new("a/.env.local")).is_some());
        assert!(named(Path::new("deploy.pem")).is_some());
        assert!(named(Path::new("SKILL.md")).is_none());
        assert!(named(Path::new("design-tokens.md")).is_none());
    }
}
