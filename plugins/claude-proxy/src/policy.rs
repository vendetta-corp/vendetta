//! The organization policy Claude fetches at each start, kept for the
//! admin's login so a start is answered at once: until it loads, Claude
//! refuses its plugins' fetches, the Mod's posts to its helper among them, and
//! the agent reads unknown. A kept answer younger than [`FRESH`] is served
//! as it is; an older one, up to [`KEEP`], is served and refreshed behind it.
//! With none, the request goes upstream and a 200 is kept.

use crate::forward::{rewrite, write_head};
use anyhow::{Result, ensure};
use std::{
    io::{BufReader, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_git_proxy::http::{Framing, Upstream, framing, read_response_head, relay};

pub const PATH: &str = "/api/claude_code/policy_limits";
/// How long a kept answer is served without asking upstream.
pub const FRESH: Duration = Duration::from_secs(10 * 60);
/// How long a kept answer is served at all, refreshed behind it.
pub const KEEP: Duration = Duration::from_secs(24 * 60 * 60);
/// The largest answer kept; a policy is a few hundred bytes.
const MAX: usize = 64 * 1024;

pub struct Answer {
    pub status: u16,
    pub reason: String,
    pub content_type: Option<Vec<u8>>,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn send(&self, client: &mut impl Write) -> Result<()> {
        let mut out = format!("HTTP/1.1 {} {}\r\n", self.status, self.reason).into_bytes();
        if let Some(kind) = &self.content_type {
            out.extend_from_slice(b"content-type: ");
            out.extend_from_slice(kind);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(format!("content-length: {}\r\n\r\n", self.body.len()).as_bytes());
        out.extend_from_slice(&self.body);
        client.write_all(&out)?;
        client.flush()?;
        Ok(())
    }
}

/// What a policy request gets.
pub enum Kept {
    /// A kept answer, fresh.
    Fresh(Arc<Answer>),
    /// A kept answer past [`FRESH`]: serve it and refresh.
    Stale(Arc<Answer>),
    None,
}

#[derive(Default)]
pub struct Policy {
    kept: Mutex<Option<(Arc<Answer>, Instant)>>,
    refreshing: AtomicBool,
}

impl Policy {
    pub fn kept(&self) -> Kept {
        self.kept_at(Instant::now())
    }

    fn kept_at(&self, now: Instant) -> Kept {
        let kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        match &*kept {
            Some((answer, at)) if now.saturating_duration_since(*at) < FRESH => {
                Kept::Fresh(answer.clone())
            }
            Some((answer, at)) if now.saturating_duration_since(*at) < KEEP => {
                Kept::Stale(answer.clone())
            }
            _ => Kept::None,
        }
    }

    /// Keeps a 200; anything else is not kept.
    pub fn keep(&self, answer: &Arc<Answer>) {
        if answer.status == 200 {
            *self.kept.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((answer.clone(), Instant::now()));
        }
    }

    /// Refreshes the kept answer on a thread, one at a time.
    pub fn refresh(
        self: &Arc<Self>,
        upstream: Upstream,
        headers: Vec<(String, Vec<u8>)>,
        target: String,
        token: String,
    ) {
        if self.refreshing.swap(true, Ordering::AcqRel) {
            return;
        }
        let policy = self.clone();
        let spawned = std::thread::Builder::new()
            .name("policy".into())
            .spawn(move || {
                match fetch(&upstream, &headers, &target, &token) {
                    Ok(answer) => policy.keep(&Arc::new(answer)),
                    Err(error) => eprintln!("vendetta-claude-proxy: policy refresh: {error:#}"),
                }
                policy.refreshing.store(false, Ordering::Release);
            });
        if spawned.is_err() {
            self.refreshing.store(false, Ordering::Release);
        }
    }
}

/// Asks upstream for the policy with the admin's token, the answer read whole.
pub fn fetch(
    upstream: &Upstream,
    headers: &[(String, Vec<u8>)],
    target: &str,
    token: &str,
) -> Result<Answer> {
    let mut stream = BufReader::with_capacity(16 * 1024, upstream.connect()?);
    let headers = rewrite(headers, Framing::None, &upstream.authority(), token);
    write_head(stream.get_mut(), "GET", target, &headers)?;
    drop(headers);
    let (status, reason, response_headers) = read_response_head(&mut stream)?;
    let response_framing = if status == 204 || status == 304 || (100..200).contains(&status) {
        Framing::None
    } else {
        framing(&response_headers, false)?
    };
    let mut body = Vec::new();
    let mut over = false;
    relay(
        response_framing,
        &mut stream,
        &mut std::io::sink(),
        Some(MAX as u64),
        &mut |bytes| {
            if body.len() + bytes.len() <= MAX {
                body.extend_from_slice(bytes);
            } else {
                over = true;
            }
        },
    )?;
    ensure!(!over, "The policy answer is too large");
    let content_type =
        vendetta_git_proxy::http::header(&response_headers, "content-type").map(<[u8]>::to_vec);
    Ok(Answer {
        status,
        reason,
        content_type,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16) -> Arc<Answer> {
        Arc::new(Answer {
            status,
            reason: "OK".into(),
            content_type: Some(b"application/json".to_vec()),
            body: br#"{"restrictions":{}}"#.to_vec(),
        })
    }

    #[test]
    fn a_kept_answer_is_fresh_then_stale_then_gone() {
        let policy = Policy::default();
        assert!(matches!(policy.kept(), Kept::None));
        policy.keep(&answer(503));
        assert!(matches!(policy.kept(), Kept::None), "only a 200 is kept");
        policy.keep(&answer(200));
        let now = Instant::now();
        assert!(matches!(policy.kept_at(now), Kept::Fresh(_)));
        assert!(matches!(policy.kept_at(now + FRESH), Kept::Stale(_)));
        assert!(matches!(policy.kept_at(now + KEEP), Kept::None));
    }

    #[test]
    fn an_answer_is_sent_with_its_type_and_length_only() {
        let mut out = Vec::new();
        answer(200).send(&mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 19\r\n\r\n{\"restrictions\":{}}"
        );
    }
}
