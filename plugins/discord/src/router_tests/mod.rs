//! The router over Discord's own adapter and its status cards, with the
//! router crate's harness.

#[allow(unused_imports)]
use anyhow::{Context, Result, bail, ensure};
#[allow(unused_imports)]
use base64::{Engine as _, engine::general_purpose::STANDARD};
#[allow(unused_imports)]
use parking_lot::Mutex;
#[allow(unused_imports)]
use serde_json::{Value, json};
#[allow(unused_imports)]
use std::os::unix::fs::PermissionsExt;
#[allow(unused_imports)]
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
#[allow(unused_imports)]
use tempfile::TempDir;
use vendetta_chat_router::router::harness::*;
use vendetta_chat_router::router::*;
use vendetta_chat_router::testing::*;
#[allow(unused_imports)]
use vendetta_chat_router::{
    Destination, Format, HistoryCursor, Incoming, InputOutcome, RenameOutcome, Transport,
    backend::Backend,
};
#[allow(unused_imports)]
use vendetta_media::Image;
#[allow(unused_imports)]
use vendetta_protocol::{Deletion, DeletionState, Provider};

mod platform;
mod status_cards;

/// Discord's status cards and dashboard, which these tests read.
fn discord_drawing() -> Arc<dyn vendetta_chat_router::StatusDrawing> {
    Arc::new(crate::presentation::Drawing)
}
