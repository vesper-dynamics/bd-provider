//! Test-only duplex hook for deterministic in-process provider replay.
//! Compiled only when the `test-hook` feature is explicitly enabled.
use std::{future::Future, pin::Pin, sync::OnceLock};
use tokio::io::DuplexStream;

/// Failure reported by a test fixture.
pub type FixtureError = Box<dyn std::error::Error + Send + Sync>;

/// Future driving the synthetic server half of a duplex stream.
pub type ServerFuture = Pin<Box<dyn Future<Output = Result<(), FixtureError>> + Send>>;

/// Factory invoked before opening a loopback TCP socket in tests.
pub type Connector = fn(u16) -> Result<Option<(DuplexStream, ServerFuture)>, FixtureError>;

static HOOK: OnceLock<Connector> = OnceLock::new();

/// Register the process-wide duplex replay connector for tests. Returns the
/// connector if another one is already registered, which stays in effect.
pub fn install(connector: Connector) -> Result<(), Connector> {
    HOOK.set(connector)
}

pub(crate) fn connect(port: u16) -> Result<Option<(DuplexStream, ServerFuture)>, FixtureError> {
    match HOOK.get() {
        Some(factory) => factory(port),
        None => Ok(None),
    }
}
