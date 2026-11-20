//! A harness as the worker calls it ([`Harness`]), answered from its
//! [`ProviderPlugin`]: what a harness plugin serves on its socket.

use crate::ProviderPlugin;
use anyhow::Result;
use vendetta_harness::{CONTRACT, Harness, wire::Hello};

/// `plugin`, answering the worker's calls. It answers those its
/// capabilities promise as each moves behind the socket; the rest are
/// `unsupported`.
pub struct Served(pub &'static dyn ProviderPlugin);

impl Harness for Served {
    fn hello(&self) -> Result<Hello> {
        Ok(Hello {
            id: self.0.declaration().id,
            contract: CONTRACT,
            pid: std::process::id(),
        })
    }
}
