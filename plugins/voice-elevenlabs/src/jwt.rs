//! The HS256 token ElevenLabs signs each upstream call with, in
//! `X-Elevenlabs-Speech-Engine-Authorization`, keyed by `sha256(api key)`.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;

pub(crate) const HEADER: &str = "x-elevenlabs-speech-engine-authorization";
const ISSUER: &str = "https://api.elevenlabs.io/convai/speech-engine";
const SUBJECT: &str = "convai_speech_engine_upstream";
const LEEWAY_SECONDS: i64 = 60;
/// Longer tokens are refused unread.
const MAX_TOKEN_BYTES: usize = 4096;

/// What a valid token says about the call.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Claims {
    /// The conversation, when the token names one.
    pub conversation: Option<String>,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
}

#[derive(Deserialize)]
struct Body {
    iss: String,
    sub: String,
    exp: i64,
    iat: i64,
    #[serde(default)]
    conversation_id: Option<String>,
}

/// Checks `token` (with or without a `Bearer ` prefix) against `key` at
/// `now` (Unix seconds): signature first, then issuer, subject, and times.
pub(crate) fn verify(token: &str, key: &[u8; 32], now: i64) -> Result<Claims> {
    let token = token.trim();
    let token = token.strip_prefix("Bearer ").unwrap_or(token);
    ensure!(token.len() <= MAX_TOKEN_BYTES, "Token too long");
    let mut parts = token.split('.');
    let (Some(header), Some(body), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        bail!("Malformed token");
    };
    let signature = URL_SAFE_NO_PAD
        .decode(signature)
        .context("Malformed signature")?;
    let hmac = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    ring::hmac::verify(
        &hmac,
        &token.as_bytes()[..header.len() + 1 + body.len()],
        &signature,
    )
    .ok()
    .context("Bad signature")?;
    let header: Header =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).context("Malformed header")?)
            .context("Malformed header")?;
    ensure!(header.alg == "HS256", "Unexpected algorithm");
    let body: Body =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(body).context("Malformed claims")?)
            .context("Malformed claims")?;
    ensure!(body.iss == ISSUER, "Unexpected issuer");
    ensure!(body.sub == SUBJECT, "Unexpected subject");
    // As ElevenLabs' own verifier: 60 s either way.
    ensure!(now <= body.exp + LEEWAY_SECONDS, "Token expired");
    ensure!(
        body.iat - LEEWAY_SECONDS <= now,
        "Token issued in the future"
    );
    Ok(Claims {
        conversation: body.conversation_id,
    })
}

/// A token as ElevenLabs signs one, for tests.
#[cfg(test)]
pub(crate) fn sign(key: &[u8; 32], claims: &serde_json::Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let body = URL_SAFE_NO_PAD.encode(claims.to_string());
    let signed = format!("{header}.{body}");
    let hmac = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    let signature = URL_SAFE_NO_PAD.encode(ring::hmac::sign(&hmac, signed.as_bytes()));
    format!("{signed}.{signature}")
}

#[cfg(test)]
pub(crate) fn claims(now: i64) -> serde_json::Value {
    serde_json::json!({"iss": ISSUER, "sub": SUBJECT, "iat": now, "exp": now + 300})
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [7; 32];
    const NOW: i64 = 1_800_000_000;

    #[test]
    fn a_token_signed_with_the_key_passes() {
        let token = sign(&KEY, &claims(NOW));
        assert_eq!(
            verify(&token, &KEY, NOW).unwrap(),
            Claims { conversation: None }
        );
        assert!(verify(&format!("Bearer {token}"), &KEY, NOW).is_ok());
        let mut named = claims(NOW);
        named["conversation_id"] = "conv_1".into();
        assert_eq!(
            verify(&sign(&KEY, &named), &KEY, NOW).unwrap().conversation,
            Some("conv_1".into())
        );
    }

    #[test]
    fn other_keys_claims_and_times_are_refused() {
        assert!(verify(&sign(&[8; 32], &claims(NOW)), &KEY, NOW).is_err());
        let token = sign(&KEY, &claims(NOW));
        // A changed body breaks the signature.
        let mut parts: Vec<&str> = token.split('.').collect();
        let forged = URL_SAFE_NO_PAD.encode(claims(NOW + 9999).to_string());
        parts[1] = &forged;
        assert!(verify(&parts.join("."), &KEY, NOW).is_err());
        for (field, value) in [
            ("iss", serde_json::json!("https://example.invalid")),
            ("sub", serde_json::json!("someone")),
            ("exp", serde_json::json!(NOW - 61)),
            ("iat", serde_json::json!(NOW + 61)),
        ] {
            let mut bad = claims(NOW);
            bad[field] = value;
            assert!(verify(&sign(&KEY, &bad), &KEY, NOW).is_err(), "{field}");
        }
        let mut undated = claims(NOW);
        undated.as_object_mut().unwrap().remove("iat");
        assert!(verify(&sign(&KEY, &undated), &KEY, NOW).is_err());
        // Within the leeway.
        let mut late = claims(NOW);
        late["exp"] = (NOW - 59).into();
        assert!(verify(&sign(&KEY, &late), &KEY, NOW).is_ok());
        let none = format!(
            "{}.{}.",
            URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#),
            URL_SAFE_NO_PAD.encode(claims(NOW).to_string())
        );
        assert!(verify(&none, &KEY, NOW).is_err());
        assert!(verify("", &KEY, NOW).is_err());
        assert!(verify("a.b", &KEY, NOW).is_err());
    }
}
