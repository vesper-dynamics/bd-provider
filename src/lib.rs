//! Bounded model transport, SSE/tool-call stream decoding, provider profiles
//! and sensitive payload tracing.
//!
//! Callers supply cleaned, budgeted packets produced by [`bd_context::request`].
//! This crate reads no observations or workspace files and chooses no command
//! syntax, default path or environment variable for its host.
//!
//! | Path | Purpose |
//! | --- | --- |
//! | [`chat`], [`chat_tools`] | One request to a numeric loopback server |
//! | [`chat_external`] | One explicit-text request over HTTPS |
//! | [`list_models`] | Ask a loopback server for its model names |
//! | [`settings`] | Validated endpoints and the session's provider profile |
//! | [`trace`] | Opt-in capture of sensitive payloads |
//!
//! Each request ends at its endpoint's deadline. Dropping the future cancels it
//! and stops the HTTPS helper process.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod error;
#[cfg(feature = "test-hook")]
pub mod hook;
mod https;
mod models;
pub mod settings;
mod stream;
pub mod trace;
mod transport;

pub use error::{Error, Result, StatusProblem};
pub use models::list_models;
pub use stream::{ToolCall, TurnOutput};
pub use transport::{Chunk, OutputLimit, chat, chat_external, chat_tools};
