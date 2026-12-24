//! Bounded model transport, SSE/tool-call stream decoding, provider profiles
//! and sensitive payload tracing for Weft.
//!
//! This crate has no access to Brush, the terminal lease, host observers or
//! workspace files. Callers supply cleaned, budgeted packets produced by
//! `bd_context::context`.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[cfg(feature = "test-hook")]
pub mod hook;
mod https;
mod models;
pub mod settings;
mod stream;
pub mod trace;
mod transport;

pub use models::list as list_models;
pub use stream::{ToolCall, TurnOutput};
pub use transport::{Chunk, OutputLimit, chat, chat_external, chat_tools};
