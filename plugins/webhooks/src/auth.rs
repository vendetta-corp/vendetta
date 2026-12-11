//! How a request proves it comes from the hook's sender: the shared secret as
//! a bearer token, or an HMAC-SHA256 signature of the body made with it.
//! Comparisons take the same time whatever the bytes.
use serde::Deserialize;

/// Signatures `auth = "hmac"` reads unless `signature_header` names another.
pub const DEFAULT_SIGNATURE_HEADER: &str = "X-Vendetta-Signature-256";
const GITHUB_HEADER: &str = "X-Hub-Signature-256";

/// How a request proves it knows a hook's secret.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The secret itself, as `Authorization: Bearer SECRET`.
    #[default]
    Bearer,
    /// GitHub's signature of the body, `X-Hub-Signature-256: sha256=HEX`.
    Github,
    /// A signature of the body with the secret, `sha256=HEX` or the bare hex, in
    /// `signature_header`.
    Hmac,
}

pub struct Auth {
    kind: Kind,
    header: String,
    secret: Vec<u8>,
    key: ring::hmac::Key,
}

impl Auth {
    pub fn new(kind: Kind, header: Option<&str>, secret: &str) -> Self {
        Self {
            kind,
            header: match kind {
                Kind::Bearer => "Authorization".into(),
                Kind::Github => GITHUB_HEADER.into(),
                Kind::Hmac => header.unwrap_or(DEFAULT_SIGNATURE_HEADER).into(),
            },
            secret: secret.as_bytes().to_vec(),
            key: ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes()),
        }
    }

    /// Whether `headers` (name, value) carry the secret or a signature of `body`.
    pub fn verify(&self, headers: &[(String, Vec<u8>)], body: &[u8]) -> bool {
        let mut values = headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(&self.header))
            .map(|(_, value)| value.as_slice());
        // One credential only: a second could be a guess riding along.
        let (Some(value), None) = (values.next(), values.next()) else {
            return false;
        };
        match self.kind {
            Kind::Bearer => value
                .strip_prefix(b"Bearer ")
                .is_some_and(|token| equal(token, &self.secret)),
            Kind::Github => value
                .strip_prefix(b"sha256=")
                .is_some_and(|hex| self.signed(hex, body)),
            Kind::Hmac => self.signed(value.strip_prefix(b"sha256=").unwrap_or(value), body),
        }
    }

    fn signed(&self, hex: &[u8], body: &[u8]) -> bool {
        decode_hex(hex).is_some_and(|tag| ring::hmac::verify(&self.key, body, &tag).is_ok())
    }
}

/// Equal bytes, compared in a time that depends only on their lengths.
fn equal(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

fn decode_hex(hex: &[u8]) -> Option<Vec<u8>> {
    let digit = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    (hex.len() == 64)
        .then(|| {
            hex.chunks(2)
                .map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?))
                .collect()
        })
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    // HMAC-SHA256("key", "The quick brown fox jumps over the lazy dog").
    const FOX: &str = "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8";
    const BODY: &[u8] = b"The quick brown fox jumps over the lazy dog";

    fn header(name: &str, value: &str) -> (String, Vec<u8>) {
        (name.into(), value.as_bytes().to_vec())
    }

    #[test]
    fn bearer_tokens_match_exactly_and_once() {
        let auth = Auth::new(Kind::Bearer, None, "a long enough secret");
        assert!(auth.verify(
            &[header("authorization", "Bearer a long enough secret")],
            b""
        ));
        for wrong in [
            "Bearer a long enough secreT",
            "Bearer a long enough secret ",
            "bearer a long enough secret",
            "a long enough secret",
        ] {
            assert!(
                !auth.verify(&[header("Authorization", wrong)], b""),
                "{wrong}"
            );
        }
        assert!(!auth.verify(&[], b""));
        let right = header("Authorization", "Bearer a long enough secret");
        assert!(!auth.verify(&[right.clone(), right], b""));
    }

    #[test]
    fn github_signs_the_exact_body_with_its_prefix() {
        let auth = Auth::new(Kind::Github, Some("ignored"), "key");
        let signature = format!("sha256={FOX}");
        assert!(auth.verify(&[header("x-hub-signature-256", &signature)], BODY));
        assert!(auth.verify(
            &[header(
                "X-Hub-Signature-256",
                &signature.to_uppercase().replace("SHA256=", "sha256=")
            )],
            BODY
        ));
        assert!(!auth.verify(
            &[header("X-Hub-Signature-256", &signature)],
            b"The quick brown fox"
        ));
        assert!(!auth.verify(&[header("X-Hub-Signature-256", FOX)], BODY));
        assert!(!auth.verify(&[header("X-Vendetta-Signature-256", &signature)], BODY));
        assert!(!auth.verify(&[header("X-Hub-Signature-256", "sha256=zz")], BODY));
    }

    #[test]
    fn generic_signatures_read_their_header_with_or_without_the_prefix() {
        let auth = Auth::new(Kind::Hmac, None, "key");
        assert!(auth.verify(&[header(DEFAULT_SIGNATURE_HEADER, FOX)], BODY));
        assert!(auth.verify(
            &[header(DEFAULT_SIGNATURE_HEADER, &format!("sha256={FOX}"))],
            BODY
        ));
        let forgejo = Auth::new(Kind::Hmac, Some("X-Forgejo-Signature"), "key");
        assert!(forgejo.verify(&[header("x-forgejo-signature", FOX)], BODY));
        assert!(!forgejo.verify(&[header(DEFAULT_SIGNATURE_HEADER, FOX)], BODY));
        let mut tampered = FOX.to_owned();
        tampered.replace_range(..1, "0");
        assert!(!auth.verify(&[header(DEFAULT_SIGNATURE_HEADER, &tampered)], BODY));
    }
}
